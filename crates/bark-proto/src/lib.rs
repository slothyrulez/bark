//! What both ends of a message agree on: names, ids, frames and limits. No I/O.

#![deny(clippy::disallowed_methods)]

mod address;
mod content_type;
mod file;
mod frame;
mod keys;
mod mailbox_id;
mod message;
mod message_id;
mod name;
mod pairing;
mod state;
mod text;

pub use address::{Address, AddressError, SessionAddress, Wildcard};
pub use content_type::{ContentType, ContentTypeError};
pub use file::{FileHash, FileHashError, SentFile, is_hard_to_read};
pub use frame::{
    ALPN, EXPIRY_MAX, End, FRAME_MAX, Frame, FrameError, FrameReader, Presence, Refusal,
    SESSIONS_MAX,
};
pub use keys::{BadSignature, MachineKey, MachineKeyError, Signature, SigningKey};
pub use mailbox_id::{MailboxId, MailboxIdError};
pub use message::{Broadcast, DEPTH_MAX, Draft, HOPS_MAX, Message, Unverified, Verified};
pub use message_id::{MessageId, MessageIdError};
pub use name::{
    AGENT_MAX, AgentName, AgentNameError, MachineName, NAME_MAX, NameError, SessionName,
};
pub use pairing::{
    Introduction, PAIRING_ALPN, PAIRING_MAX, PairingError, PairingRequest, PairingSecret,
};
pub use state::{
    Acked, Break, Change, Checked, Load, Notice, Notices, Origin, Page, PairingNews, Queue, Reason,
    Renamed, Sent, Share, Step, Track, Waiting, Why,
};
pub use text::{TEXT_MAX, Text, is_invisible};

/// Puts a type in a frame as the text that `Display` writes and `FromStr` checks.
macro_rules! travels_as_text {
    ($type:ty) => {
        impl serde::Serialize for $type {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> serde::Deserialize<'de> for $type {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = <String as serde::Deserialize>::deserialize(deserializer)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}

travels_as_text!(AgentName);
travels_as_text!(ContentType);
travels_as_text!(FileHash);
travels_as_text!(MachineKey);
travels_as_text!(MachineName);
travels_as_text!(MailboxId);
travels_as_text!(MessageId);
travels_as_text!(SessionName);
travels_as_text!(SessionAddress);
travels_as_text!(Signature);
