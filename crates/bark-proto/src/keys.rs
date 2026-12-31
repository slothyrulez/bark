use std::fmt;
use std::str::FromStr;

use data_encoding::HEXLOWER;
use ed25519_dalek::{Signer, VerifyingKey};
use zeroize::Zeroizing;

/// Names a machine to every other one, and checks what it signed. Names such as `nook` are private
/// to the machine that uses them.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct MachineKey(VerifyingKey);

/// The text is not a machine's key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not a machine key")]
pub struct MachineKeyError;

/// What a machine's node signs messages with. It never leaves the machine.
pub struct SigningKey(ed25519_dalek::SigningKey);

#[derive(Clone, PartialEq, Eq)]
pub struct Signature([u8; 64]);

/// The signature does not fit: another machine made it, or something was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the signature is not valid")]
pub struct BadSignature;

impl SigningKey {
    /// A new key, from the system's random numbers.
    pub fn generate() -> Self {
        let mut secret = Zeroizing::new([0; 32]);
        getrandom::fill(secret.as_mut()).expect("the system has no random numbers");
        Self::from_bytes(&secret)
    }

    pub fn from_bytes(secret: &[u8; 32]) -> Self {
        Self(ed25519_dalek::SigningKey::from_bytes(secret))
    }

    /// The secret itself, to store it. It is wiped from memory when dropped.
    pub fn to_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    pub fn machine_key(&self) -> MachineKey {
        MachineKey(self.0.verifying_key())
    }

    pub(crate) fn sign_bytes(&self, bytes: &[u8]) -> Signature {
        Signature(self.0.sign(bytes).to_bytes())
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SigningKey(hidden)")
    }
}

impl MachineKey {
    pub fn from_bytes(bytes: &[u8; 32]) -> Result<Self, MachineKeyError> {
        match VerifyingKey::from_bytes(bytes) {
            // With a weak key, one signature fits many messages. And a key has one spelling: a few
            // points can be written in two ways.
            Ok(key) if !key.is_weak() && key.to_edwards().compress().as_bytes() == bytes => {
                Ok(Self(key))
            }
            _ => Err(MachineKeyError),
        }
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    /// The strict check: it also refuses signatures that could be changed and still fit.
    pub(crate) fn verify(&self, bytes: &[u8], signature: &Signature) -> Result<(), BadSignature> {
        let signature = ed25519_dalek::Signature::from_bytes(&signature.0);
        self.0
            .verify_strict(bytes, &signature)
            .map_err(|_| BadSignature)
    }
}

impl FromStr for MachineKey {
    type Err = MachineKeyError;

    fn from_str(text: &str) -> Result<Self, MachineKeyError> {
        Self::from_bytes(&from_hex(text).ok_or(MachineKeyError)?)
    }
}

impl Signature {
    pub fn as_bytes(&self) -> &[u8; 64] {
        &self.0
    }
}

impl From<[u8; 64]> for Signature {
    fn from(bytes: [u8; 64]) -> Self {
        Self(bytes)
    }
}

impl FromStr for Signature {
    type Err = BadSignature;

    fn from_str(text: &str) -> Result<Self, BadSignature> {
        from_hex(text).map(Self).ok_or(BadSignature)
    }
}

pub(crate) fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    HEXLOWER.decode(text.as_bytes()).ok()?.try_into().ok()
}

impl fmt::Display for MachineKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&HEXLOWER.encode(self.as_bytes()))
    }
}

impl fmt::Debug for MachineKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MachineKey({self})")
    }
}

impl fmt::Display for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&HEXLOWER.encode(&self.0))
    }
}

impl fmt::Debug for Signature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Signature({self})")
    }
}
