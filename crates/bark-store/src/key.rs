use std::fmt;

use data_encoding::HEXLOWER;
use zeroize::Zeroizing;

/// What the database is encrypted with. It is wiped from memory when dropped, but Turso keeps a copy
/// of its own while the database is open.
pub struct StoreKey(Zeroizing<[u8; 32]>);

impl StoreKey {
    /// A new key, from the system's random numbers.
    pub fn generate() -> Self {
        let mut bytes = Zeroizing::new([0; 32]);
        getrandom::fill(bytes.as_mut()).expect("the system has no random numbers");
        Self(bytes)
    }

    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        Self(Zeroizing::new(*bytes))
    }

    /// The key itself, to store it.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub(crate) fn to_hex(&self) -> String {
        HEXLOWER.encode(self.as_bytes())
    }
}

impl fmt::Debug for StoreKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StoreKey(hidden)")
    }
}
