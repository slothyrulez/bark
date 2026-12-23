use std::fmt;
use std::str::FromStr;

use uuid::{Uuid, Variant, Version};

/// Names one message on every machine. It is random, so machines need not agree on anything, and
/// it tells nothing about when or where the message was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(Uuid);

/// The text is not a message id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a message id")]
pub struct MessageIdError;

impl MessageId {
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }
}

impl FromStr for MessageId {
    type Err = MessageIdError;

    /// Accepts the one spelling that `Display` writes.
    fn from_str(text: &str) -> Result<Self, MessageIdError> {
        let uuid: Uuid = text.parse().map_err(|_| MessageIdError)?;
        let random =
            uuid.get_version() == Some(Version::Random) && uuid.get_variant() == Variant::RFC4122;
        let id = Self(uuid);
        if random && id.to_string() == text {
            Ok(id)
        } else {
            Err(MessageIdError)
        }
    }
}

impl fmt::Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.hyphenated().fmt(f)
    }
}
