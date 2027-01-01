use std::fmt;
use std::str::FromStr;

use uuid::{Uuid, Variant, Version};

/// Names one message on every machine. Most of it is random, so machines need not agree on anything. It starts with the
/// time at which it was made, by the clock of whoever made it, so ids of one machine sort in that order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(Uuid);

/// The text is not a message id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a message id")]
pub struct MessageIdError;

impl MessageId {
    pub fn random() -> Self {
        Self(Uuid::now_v7())
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        self.0.as_bytes()
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Result<Self, MessageIdError> {
        // Ids were of version 4 before `bark/5`.
        let uuid = of_version(bytes, &[Version::SortRand, Version::Random]);
        uuid.map(Self).ok_or(MessageIdError)
    }

    /// The same one for a node from before `bark/5`, which takes only ids of version 4. Another id stays another.
    #[must_use]
    pub fn for_older(&self) -> Self {
        let mut bytes = *self.as_bytes();
        bytes[6] = 0x40 | bytes[6] & 0x0f;
        Self(Uuid::from_bytes(bytes))
    }
}

impl FromStr for MessageId {
    type Err = MessageIdError;

    /// Accepts the one spelling that `Display` writes.
    fn from_str(text: &str) -> Result<Self, MessageIdError> {
        Self::from_bytes(spelled(text).ok_or(MessageIdError)?)
    }
}

/// The bytes of a UUID in the one spelling that bark writes.
pub(crate) fn spelled(text: &str) -> Option<[u8; 16]> {
    let uuid: Uuid = text.parse().ok()?;
    (uuid.hyphenated().to_string() == text).then(|| uuid.into_bytes())
}

pub(crate) fn of_version(bytes: [u8; 16], versions: &[Version]) -> Option<Uuid> {
    let uuid = Uuid::from_bytes(bytes);
    let version = uuid.get_version()?;
    let is_one = versions.contains(&version) && uuid.get_variant() == Variant::RFC4122;
    is_one.then_some(uuid)
}

impl fmt::Display for MessageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.hyphenated().fmt(f)
    }
}
