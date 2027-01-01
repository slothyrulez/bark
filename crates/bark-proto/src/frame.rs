use std::fmt;
use std::time::Duration;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use crate::{MailboxId, Message, MessageId, SessionName};

/// Names the protocol and its version when two machines connect. Machines that speak different
/// versions find out then, before any frame.
pub const ALPN: &[u8] = b"bark/5";

/// The most bytes of JSON in a frame. Room for a text of `TEXT_MAX`, also when JSON needs six
/// bytes for each of its characters.
pub const FRAME_MAX: usize = 2 * 1024 * 1024;

/// The most sessions that a machine names to another.
pub const SESSIONS_MAX: usize = 100;

/// The longest a message may live. A setting can lower it, not raise it.
pub const EXPIRY_MAX: Duration = Duration::from_secs(30 * 24 * 60 * 60);

const KINDS: [&[u8]; 7] = [
    b"message",
    b"accepted",
    b"refused",
    b"receipt",
    b"confirmed",
    b"who",
    b"sessions",
];

/// One thing a machine tells another. On the wire: a length in four bytes, then that much JSON. The
/// kind comes first in it, so nothing has to be kept in memory before the fields are known.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Frame {
    Message {
        /// Time left, not a date, so the two machines' clocks are never compared. It travels in
        /// whole milliseconds, and is at most `EXPIRY_MAX`. It changes on the way, so the signature
        /// does not cover it.
        #[serde(rename = "expires_in_ms", with = "milliseconds")]
        expires_in: Duration,
        signed: Box<Message>,
    },
    /// The message is on the receiver's disk.
    Accepted {
        id: MessageId,
    },
    Refused {
        id: MessageId,
        reason: Refusal,
    },
    /// How a message that was accepted ended.
    Receipt {
        id: MessageId,
        end: End,
    },
    /// The receipt is on the disk of the message's sender.
    Confirmed {
        id: MessageId,
    },
    /// Asks for `Sessions`.
    Who {},
    /// The mailboxes of a machine, as it says. At most `SESSIONS_MAX`, first those that a message
    /// reaches soonest.
    Sessions {
        sessions: Vec<(SessionName, Presence, MailboxId)>,
        /// How many it has besides these.
        more: u32,
    },
}

/// Whether a message to a mailbox is seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Presence {
    /// A message wakes its session.
    Listening,
    /// Its session is busy, or has no hook. It sees a message later.
    Running,
    /// It has no session now.
    Away,
}

/// Why a message was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    MailboxFull,
    UnknownRecipient,
    TooLarge,
    BadSignature,
    /// It passes on a chain of forwards deeper than this machine takes.
    TooDeep,
    /// It passes on a message that was not written to the machine that passes it on.
    NotTheirs,
    /// The files of another message from the same machine are on their way.
    OneAtATime,
    /// Its files cannot be kept for now.
    NoRoom,
    FilesTooLarge,
    /// They are not any more what the message says. Its sender's own machine finds that.
    FilesChanged,
    /// Their names are not allowed, or what came is not what the message says.
    BadFiles,
}

impl Refusal {
    /// Whether the message stays queued to be sent again, or ends here.
    pub fn is_retryable(self) -> bool {
        match self {
            Self::MailboxFull | Self::OneAtATime | Self::NoRoom => true,
            Self::UnknownRecipient
            | Self::TooLarge
            | Self::BadSignature
            | Self::TooDeep
            | Self::NotTheirs
            | Self::FilesTooLarge
            | Self::FilesChanged
            | Self::BadFiles => false,
        }
    }
}

/// How a message ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    Acked,
    Refused,
    Expired,
}

/// What is wrong with a frame. It never quotes the frame, which may hold a message's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("a frame has at most {FRAME_MAX} bytes")]
    TooLong,
    #[error("the stream ended inside a frame")]
    CutShort,
    #[error("the frame is not JSON")]
    NotJson,
    #[error("the frame is of an unknown kind")]
    UnknownKind,
    #[error("the frame's fields are wrong")]
    WrongShape,
}

impl Frame {
    /// The frame as bytes, with its length in front.
    pub fn encode(&self) -> Result<Vec<u8>, FrameError> {
        let mut bytes = vec![0; 4];
        serde_json::to_writer(&mut bytes, self).expect("a frame holds only what JSON can");
        let length = bytes.len() - 4;
        if length > FRAME_MAX {
            return Err(FrameError::TooLong);
        }
        bytes[..4].copy_from_slice(&(length as u32).to_be_bytes());
        Ok(bytes)
    }

    fn from_json(json: &[u8]) -> Result<Self, FrameError> {
        match serde_json::from_slice(json) {
            // A frame has one encoding. serde would also take spaces, other orders and lists.
            Ok(frame) if serde_json::to_vec::<Self>(&frame).is_ok_and(|one| one == json) => {
                Ok(frame)
            }
            Ok(_) => Err(FrameError::WrongShape),
            Err(_) if !is_json(json) => Err(FrameError::NotJson),
            Err(_) => match kind(json) {
                Some(kind) if !KINDS.contains(&kind) => Err(FrameError::UnknownKind),
                _ => Err(FrameError::WrongShape),
            },
        }
    }
}

fn is_json(bytes: &[u8]) -> bool {
    // serde does not look inside the text it ignores, so whether it is Unicode is asked first.
    str::from_utf8(bytes).is_ok_and(|text| serde_json::from_str::<IgnoredAny>(text).is_ok())
}

/// The first word of a frame, if it starts like one.
fn kind(json: &[u8]) -> Option<&[u8]> {
    json.strip_prefix(b"{\"")?
        .split(|&byte| byte == b'"')
        .next()
}

/// Finds the frames in a stream of bytes, however the bytes are cut. It holds only what arrived,
/// never room for what a length promises. After an error it gives that error again.
#[derive(Default)]
pub struct FrameReader {
    buffer: Vec<u8>,
}

impl FrameReader {
    pub fn push(&mut self, bytes: &[u8]) {
        self.buffer.extend_from_slice(bytes);
    }

    /// The next frame, or `None` until more bytes arrive. Call it until then after each `push`.
    pub fn next_frame(&mut self) -> Result<Option<Frame>, FrameError> {
        let Some((length, rest)) = self.buffer.split_first_chunk::<4>() else {
            return Ok(None);
        };
        let length = u32::from_be_bytes(*length) as usize;
        if length > FRAME_MAX {
            return Err(FrameError::TooLong);
        }
        let Some(json) = rest.get(..length) else {
            return Ok(None);
        };
        let frame = Frame::from_json(json)?;
        self.buffer.drain(..4 + length);
        Ok(Some(frame))
    }

    /// Call it when the stream has ended: bytes left over are a frame cut short.
    pub fn finish(&self) -> Result<(), FrameError> {
        if self.buffer.is_empty() {
            Ok(())
        } else {
            Err(FrameError::CutShort)
        }
    }
}

/// The size only: the bytes may hold a message's text.
impl fmt::Debug for FrameReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FrameReader({} bytes waiting)", self.buffer.len())
    }
}

mod milliseconds {
    use std::time::Duration;

    use serde::de::Error;
    use serde::{Deserialize, Deserializer, Serializer};

    use super::EXPIRY_MAX;

    pub fn serialize<S: Serializer>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(duration.min(&EXPIRY_MAX).as_millis() as u64)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        let left = Duration::from_millis(u64::deserialize(deserializer)?);
        if left > EXPIRY_MAX {
            return Err(D::Error::custom("more than the longest expiry"));
        }
        Ok(left)
    }
}
