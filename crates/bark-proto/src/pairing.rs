use std::fmt;
use std::net::{IpAddr, SocketAddr};

use data_encoding::HEXLOWER;
use serde::de::{DeserializeOwned, Error};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::Zeroizing;

use crate::{BadSignature, MachineKey, Signature, SigningKey};

/// Names the protocol that pairs two machines, and its version.
pub const PAIRING_ALPN: &[u8] = b"bark-pairing/1";

/// The most bytes in anything that one machine tells the other while they pair.
pub const PAIRING_MAX: usize = 1024;

const LABEL: &[u8] = b"bark introduction 1\0";

/// Shows that a machine was invited. It works once.
#[derive(Clone)]
pub struct PairingSecret(Zeroizing<[u8; 16]>);

/// What the machine that was invited asks with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairingRequest {
    pub secret: PairingSecret,
    pub from: Introduction,
}

/// What a machine says about itself to the one it pairs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Introduction {
    /// What its messages are signed with.
    pub machine: MachineKey,
    /// Where its link listens.
    #[serde(deserialize_with = "canonical")]
    pub address: SocketAddr,
    pub signature: Signature,
}

/// It never quotes what was sent, which may hold the secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the other machine did not say what is needed to pair")]
pub struct PairingError;

impl PairingSecret {
    /// A new one, from the system's random numbers.
    pub fn generate() -> Self {
        let mut secret = Zeroizing::new([0; 16]);
        getrandom::fill(secret.as_mut()).expect("the system has no random numbers");
        Self(secret)
    }

    pub fn from_bytes(secret: [u8; 16]) -> Self {
        Self(Zeroizing::new(secret))
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl SigningKey {
    /// Between the machines with these keys on the link. So it says nothing to anybody else, and
    /// nobody can say that this machine's signing key is theirs.
    pub fn introduce(&self, own: &[u8; 32], to: &[u8; 32], address: SocketAddr) -> Introduction {
        let mut introduction = Introduction {
            machine: self.machine_key(),
            address: SocketAddr::new(address.ip().to_canonical(), address.port()),
            signature: [0; 64].into(),
        };
        introduction.signature = self.sign_bytes(&introduction.signed_bytes(own, to));
        introduction
    }
}

impl Introduction {
    /// Checks that the machine `from` holds the signing key that it names, and says so to `to`. Both
    /// are keys on the link, and have to come from there.
    pub fn verify(&self, from: &[u8; 32], to: &[u8; 32]) -> Result<(), BadSignature> {
        let bytes = self.signed_bytes(from, to);
        self.machine.verify(&bytes, &self.signature)
    }

    /// Every field but the last has a fixed length, so nothing can move from one to the next.
    fn signed_bytes(&self, from: &[u8; 32], to: &[u8; 32]) -> Vec<u8> {
        let ip = match self.address.ip() {
            IpAddr::V4(ip) => ip.to_ipv6_mapped(),
            IpAddr::V6(ip) => ip,
        };
        let port = self.address.port().to_be_bytes();
        let machine = self.machine.as_bytes();
        [LABEL, from, to, machine, &ip.octets(), &port].concat()
    }

    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    pub fn decode(json: &[u8]) -> Result<Self, PairingError> {
        decode(json)
    }
}

impl PairingRequest {
    pub fn encode(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(encode(self))
    }

    pub fn decode(json: &[u8]) -> Result<Self, PairingError> {
        decode(json)
    }
}

fn encode(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("it holds only what JSON can")
}

/// Each has one encoding. serde would also take spaces, other orders and lists.
fn decode<T: DeserializeOwned + Serialize>(json: &[u8]) -> Result<T, PairingError> {
    let value = serde_json::from_slice(json).map_err(|_| PairingError)?;
    let is_the_one = Zeroizing::new(encode(&value)).as_slice() == json;
    is_the_one.then_some(value).ok_or(PairingError)
}

/// An IPv4 address has a second spelling, as IPv6.
fn canonical<'de, D: Deserializer<'de>>(deserializer: D) -> Result<SocketAddr, D::Error> {
    let at = SocketAddr::deserialize(deserializer)?;
    Ok(SocketAddr::new(at.ip().to_canonical(), at.port()))
}

impl Serialize for PairingSecret {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let text = Zeroizing::new(HEXLOWER.encode(self.as_bytes()));
        serializer.serialize_str(&text)
    }
}

impl<'de> Deserialize<'de> for PairingSecret {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = Zeroizing::new(String::deserialize(deserializer)?);
        let bytes = HEXLOWER.decode(text.as_bytes()).map(Zeroizing::new);
        let bytes = bytes
            .ok()
            .and_then(|bytes| bytes.as_slice().try_into().ok());
        bytes
            .map(Self::from_bytes)
            .ok_or_else(|| D::Error::custom("not a secret"))
    }
}

impl fmt::Debug for PairingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingSecret(hidden)")
    }
}
