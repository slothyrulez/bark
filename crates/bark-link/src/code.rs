use std::fmt;
use std::net::{Ipv6Addr, SocketAddr};
use std::str::FromStr;

use bark_proto::PairingSecret;
use data_encoding::BASE64URL_NOPAD;
use zeroize::Zeroizing;

use crate::LinkKey;
use crate::transport::{holds_everywhere, ip_bytes};

/// What kind of text it is, and its version.
const START: &str = "bark1_";

/// What `bark invite` prints, and the other machine needs to pair: where the first machine is, its key,
/// and a secret that works once. Whoever has it can pair, so only `Display` shows it.
#[derive(Clone)]
pub struct Code {
    at: SocketAddr,
    key: LinkKey,
    secret: PairingSecret,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this is not a whole code from `bark invite`")]
pub struct CodeError;

impl Code {
    /// With a new secret, for the machine `key` that listens on `at`.
    pub fn new(at: SocketAddr, key: LinkKey) -> Self {
        let secret = PairingSecret::generate();
        Self { at, key, secret }
    }

    pub fn address(&self) -> SocketAddr {
        self.at
    }

    pub fn key(&self) -> LinkKey {
        self.key
    }

    pub fn secret(&self) -> &PairingSecret {
        &self.secret
    }
}

impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (ip, port) = (ip_bytes(self.at.ip()), self.at.port().to_be_bytes());
        let (key, secret) = (self.key.as_bytes(), self.secret.as_bytes());
        let bytes = Zeroizing::new([&ip[..], &port, key, secret].concat());
        write!(f, "{START}{}", BASE64URL_NOPAD.encode(&bytes))
    }
}

impl FromStr for Code {
    type Err = CodeError;

    fn from_str(text: &str) -> Result<Self, CodeError> {
        let text = text.strip_prefix(START).ok_or(CodeError)?;
        let bytes = BASE64URL_NOPAD.decode(text.as_bytes());
        let bytes = Zeroizing::new(bytes.map_err(|_| CodeError)?);
        let (ip, rest) = bytes.split_first_chunk::<16>().ok_or(CodeError)?;
        let (port, rest) = rest.split_first_chunk().ok_or(CodeError)?;
        let (key, secret) = rest.split_first_chunk().ok_or(CodeError)?;
        let ip = Ipv6Addr::from(*ip).to_canonical();
        let at = SocketAddr::new(ip, u16::from_be_bytes(*port));
        if !holds_everywhere(ip) || at.port() == 0 {
            return Err(CodeError);
        }
        Ok(Self {
            at,
            key: LinkKey::from_bytes(key).map_err(|_| CodeError)?,
            secret: PairingSecret::from_bytes(secret.try_into().map_err(|_| CodeError)?),
        })
    }
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { at, key, .. } = self;
        write!(f, "Code({at}, {key}, hidden)")
    }
}
