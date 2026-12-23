use std::fmt;
use std::str::FromStr;

use bark_proto::{MachineKey, MachineKeyError, SigningKey};
use iroh::{EndpointId, SecretKey};
use zeroize::Zeroizing;

/// Names a machine on the link, and proves that it is that machine. It is not the key that its
/// messages are checked with.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LinkKey(MachineKey);

/// What a machine proves with on the link who it is. It never leaves the machine.
#[derive(Debug)]
pub struct LinkSecret(SigningKey);

impl LinkSecret {
    /// A new one, from the system's random numbers.
    pub fn generate() -> Self {
        Self(SigningKey::generate())
    }

    pub fn from_bytes(secret: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(secret))
    }

    /// The secret itself, to store it. It is wiped from memory when dropped.
    pub fn to_bytes(&self) -> Zeroizing<[u8; 32]> {
        self.0.to_bytes()
    }

    pub fn key(&self) -> LinkKey {
        LinkKey(self.0.machine_key())
    }

    pub(crate) fn iroh(&self) -> SecretKey {
        SecretKey::from_bytes(&self.to_bytes())
    }
}

impl LinkKey {
    pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self, MachineKeyError> {
        MachineKey::from_bytes(bytes).map(Self)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    pub(crate) fn iroh(&self) -> EndpointId {
        EndpointId::from_bytes(self.as_bytes()).expect("it was checked when it was made")
    }
}

impl FromStr for LinkKey {
    type Err = MachineKeyError;

    fn from_str(text: &str) -> Result<Self, MachineKeyError> {
        text.parse().map(Self)
    }
}

impl fmt::Display for LinkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for LinkKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LinkKey({self})")
    }
}
