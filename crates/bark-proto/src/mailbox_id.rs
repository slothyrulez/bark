use std::fmt;
use std::str::FromStr;

use uuid::{Uuid, Version};

use crate::message_id::{of_version, spelled};

/// Names one mailbox for as long as it is there. Its name may change, and go to another mailbox: the id does neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MailboxId(Uuid);

/// The text is not the id of a mailbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not the id of a mailbox")]
pub struct MailboxIdError;

impl MailboxId {
    pub fn random() -> Self {
        Self(Uuid::now_v7())
    }

    /// What an agent sees of it: the last 12 characters. The first ones are only the time.
    pub fn end(&self) -> String {
        let text = self.to_string();
        text[text.len() - 12..].to_owned()
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Result<Self, MailboxIdError> {
        let uuid = of_version(bytes, &[Version::SortRand]);
        uuid.map(Self).ok_or(MailboxIdError)
    }
}

impl FromStr for MailboxId {
    type Err = MailboxIdError;

    /// Accepts the one spelling that `Display` writes.
    fn from_str(text: &str) -> Result<Self, MailboxIdError> {
        Self::from_bytes(spelled(text).ok_or(MailboxIdError)?)
    }
}

impl fmt::Display for MailboxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.hyphenated().fmt(f)
    }
}
