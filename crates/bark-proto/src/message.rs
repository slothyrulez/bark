use serde::{Deserialize, Serialize};

use crate::{
    BadSignature, ContentType, MachineKey, MailboxId, MessageId, Refusal, SentFile, SessionName,
    Signature, SigningKey, Text,
};

/// Starts everything that is signed, so a signature made for something else never fits a message.
const LABEL: &[u8] = b"bark message 1\0";

/// The deepest reply that still wakes a session. Two agents that wake each other would otherwise
/// answer each other for ever.
pub const DEPTH_MAX: u32 = 20;

/// The deepest chain of forwards that any machine takes, whatever its own setting.
pub const HOPS_MAX: usize = 16;

/// Says that a message went to every session at once, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Broadcast {
    /// It wakes nobody.
    Quiet,
}

impl Broadcast {
    fn as_str(self) -> &'static str {
        match self {
            Self::Quiet => "quiet",
        }
    }
}

/// A message before its author's node signs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub id: MessageId,
    pub from: SessionName,
    /// Of the mailbox that had the name then.
    pub from_id: Option<MailboxId>,
    pub to: SessionName,
    pub to_machine: MachineKey,
    pub in_reply_to: Option<MessageId>,
    pub depth: u32,
    pub broadcast: Option<Broadcast>,
    /// Its author does not want to wake the session.
    pub no_hurry: bool,
    pub sent_at_ms: u64,
    pub content_type: Option<ContentType>,
    pub text: Text,
}

/// A signed message, as it travels. Nobody has checked it yet: that is `verify`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub id: MessageId,
    pub from: SessionName,
    pub from_machine: MachineKey,
    /// The mailbox that wrote it, which may have another name by now. Left out in a message from before mailboxes had ids.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_id: Option<MailboxId>,
    pub to: SessionName,
    pub to_machine: MachineKey,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<MessageId>,
    /// One more than the message it answers has. 0 answers nothing, and is left out. The author's
    /// machine counts, and may count wrong.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub depth: u32,
    /// Left out for a message to sessions that its author named.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broadcast: Option<Broadcast>,
    /// Its author does not want to wake the session. Left out if not so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub no_hurry: bool,
    /// The author's clock, in milliseconds since 1970. To show, never to compare with ours.
    pub sent_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_type: Option<ContentType>,
    pub text: Text,
    /// The files that go with it. Left out if there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SentFile>,
    pub signature: Signature,
    /// What it passes on, as it was written to its author.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forward: Option<Box<Message>>,
}

/// Why a message is not taken as its author wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unverified {
    #[error("the signature is not valid")]
    BadSignature,
    #[error("it passes on a chain of more than {HOPS_MAX} forwards")]
    TooDeep,
    #[error("it passes on a message that was not written to the machine that passes it on")]
    NotTheirs,
}

impl From<BadSignature> for Unverified {
    fn from(_: BadSignature) -> Self {
        Self::BadSignature
    }
}

/// What to answer for it.
impl From<Unverified> for Refusal {
    fn from(why: Unverified) -> Self {
        match why {
            Unverified::BadSignature => Self::BadSignature,
            Unverified::TooDeep => Self::TooDeep,
            Unverified::NotTheirs => Self::NotTheirs,
        }
    }
}

/// A message that its author's machine signed and nobody changed. Whether that machine is a paired
/// one, whether the message is for us, and whether its text means well are other questions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified(Message);

impl SigningKey {
    pub fn sign(&self, draft: Draft) -> Verified {
        self.signed(self.unsigned(draft))
    }

    fn signed(&self, mut message: Message) -> Verified {
        message.signature = self.sign_bytes(&message.signed_bytes());
        Verified(message)
    }

    fn unsigned(&self, draft: Draft) -> Message {
        let Draft {
            id,
            from,
            from_id,
            to,
            to_machine,
            in_reply_to,
            depth,
            broadcast,
            no_hurry,
            sent_at_ms,
            content_type,
            text,
        } = draft;
        Message {
            id,
            from,
            from_machine: self.machine_key(),
            from_id,
            to,
            to_machine,
            in_reply_to,
            depth,
            broadcast,
            no_hurry,
            sent_at_ms,
            content_type,
            text,
            files: Vec::new(),
            signature: [0; 64].into(),
            forward: None,
        }
    }
}

impl SigningKey {
    /// A new message that files go with.
    pub fn sign_with_files(&self, draft: Draft, files: Vec<SentFile>) -> Verified {
        let message = self.unsigned(draft);
        self.signed(Message { files, ..message })
    }

    /// A new message that holds one that was written to its author, with that one's signature.
    pub fn forward(&self, draft: Draft, held: Message) -> Verified {
        let forward = Some(Box::new(held));
        let message = self.unsigned(draft);
        self.signed(Message { forward, ..message })
    }
}

impl Message {
    /// Itself, then what it passes on, down to the one that passes nothing on.
    pub fn chain(&self) -> impl Iterator<Item = &Self> {
        std::iter::successors(Some(self), |it| it.forward.as_deref())
    }

    /// The text of it and of all that it passes on, in bytes. Limits count this, or a chain could
    /// hold many times what they allow.
    pub fn bytes(&self) -> usize {
        self.chain().map(|it| it.text.as_str().len()).sum()
    }

    /// How many forwards deep it is: 0 passes nothing on.
    pub fn hops(&self) -> usize {
        self.chain().skip(1).count()
    }

    /// Checks the signature against the machine the message names as its author's, and so each one
    /// it passes on. Each of those must have been written to the machine that passes it on. A chain
    /// deeper than [`HOPS_MAX`] is not checked at all.
    pub fn verify(self) -> Result<Verified, Unverified> {
        if self.hops() > HOPS_MAX {
            return Err(Unverified::TooDeep);
        }
        let chain: Vec<&Message> = self.chain().collect();
        for pair in chain.windows(2) {
            if pair[1].to_machine != pair[0].from_machine {
                return Err(Unverified::NotTheirs);
            }
        }
        // From the innermost out, so that each one's bytes are made once.
        let mut held: Option<Vec<u8>> = None;
        for message in chain.into_iter().rev() {
            let mut bytes = message.bytes_with(held.as_deref());
            message.from_machine.verify(&bytes, &message.signature)?;
            bytes.extend(message.signature.as_bytes());
            held = Some(bytes);
        }
        Ok(Verified(self))
    }

    /// Whether it may wake the session that it is for. It arrives in any case.
    pub fn wakes(&self) -> bool {
        self.broadcast.is_none() && !self.no_hurry && self.depth <= DEPTH_MAX
    }

    /// What the signature covers: the label, then every field with its length in front, so that
    /// nothing can move from one field to the next. A field that is absent is empty. The depth, the
    /// word for a broadcast, what it passes on, that it is in no hurry, its files and the id of its author's mailbox are
    /// more fields at the end, only as far as they are needed: messages were signed before there were any.
    pub fn signed_bytes(&self) -> Vec<u8> {
        let held = self.forward.as_deref().map(|held| {
            let mut bytes = held.signed_bytes();
            bytes.extend(held.signature.as_bytes());
            bytes
        });
        self.bytes_with(held.as_deref())
    }

    /// [`Message::signed_bytes`], given those of what it passes on, with their signature.
    fn bytes_with(&self, held: Option<&[u8]>) -> Vec<u8> {
        let Self {
            id,
            from,
            from_machine,
            from_id,
            to,
            to_machine,
            in_reply_to,
            depth,
            broadcast,
            no_hurry,
            sent_at_ms,
            content_type,
            text,
            files,
            signature: _,
            forward,
        } = self;
        debug_assert_eq!(forward.is_some(), held.is_some());
        // Each of them is there if it says something, or one behind it does.
        let has_files = !files.is_empty() || from_id.is_some();
        let has_hurry = *no_hurry || has_files;
        let has_held = held.is_some() || has_hurry;
        let has_broadcast = broadcast.is_some() || has_held;
        let has_depth = *depth > 0 || has_broadcast;
        let mut bytes = LABEL.to_vec();
        let mut field = |value: &[u8]| {
            bytes.extend((value.len() as u64).to_be_bytes());
            bytes.extend(value);
        };
        field(id.to_string().as_bytes());
        field(from.as_str().as_bytes());
        field(from_machine.as_bytes());
        field(to.as_str().as_bytes());
        field(to_machine.as_bytes());
        field(
            in_reply_to
                .map(|id| id.to_string())
                .unwrap_or_default()
                .as_bytes(),
        );
        field(&sent_at_ms.to_be_bytes());
        field(
            content_type
                .as_ref()
                .map_or("", ContentType::as_str)
                .as_bytes(),
        );
        field(text.as_str().as_bytes());
        if has_depth {
            field(&depth.to_be_bytes());
        }
        if has_broadcast {
            field(broadcast.map_or("", Broadcast::as_str).as_bytes());
        }
        // Its signature too, so that no hop can be swapped for another that its author signed.
        if has_held {
            field(held.unwrap_or_default());
        }
        if has_hurry {
            field(if *no_hurry { b"no hurry" } else { b"" });
        }
        if has_files {
            let mut all = Vec::new();
            for SentFile { name, bytes, hash } in files {
                all.extend((name.len() as u64).to_be_bytes());
                all.extend(name.as_bytes());
                all.extend(bytes.to_be_bytes());
                all.extend(hash.as_bytes());
            }
            field(&all);
        }
        if let Some(id) = from_id {
            field(id.as_bytes());
        }
        bytes
    }
}

fn is_zero(depth: &u32) -> bool {
    *depth == 0
}

impl Verified {
    pub fn message(&self) -> &Message {
        &self.0
    }

    pub fn into_message(self) -> Message {
        self.0
    }
}
