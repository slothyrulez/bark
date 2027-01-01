use std::io::{self, ErrorKind};
use std::net::{IpAddr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bark_link::holds_everywhere;
use bark_proto::{EXPIRY_MAX, HOPS_MAX, TEXT_MAX};
use bark_store::Limits;
use serde::de::Error;
use serde::{Deserialize, Deserializer};

/// Where the link listens, unless the configuration names a port. Pairing uses the next one.
const PORT: u16 = 7710;

/// The node's settings. Every key is optional.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The address of this machine that other machines reach it at. Without one there is no link.
    #[serde(deserialize_with = "listen")]
    pub listen: Option<SocketAddr>,
    /// How long a message lives. In the file: a number and `s`, `m`, `h` or `d`, such as `"12h"`.
    #[serde(deserialize_with = "message_ttl")]
    pub message_ttl: Duration,
    #[serde(deserialize_with = "message_max_bytes")]
    pub message_max_bytes: usize,
    /// Messages from other machines together take at most half of it, rounded up.
    pub mailbox_max_messages: NonZeroU32,
    /// How deep a chain of forwards may be, to send or to take.
    #[serde(deserialize_with = "forward_hops_max")]
    pub forward_hops_max: usize,
    /// How much the files of one message may have in all.
    #[serde(deserialize_with = "files_max_bytes")]
    pub files_max_bytes: u64,
    /// How much the files may have in all that are kept from one other machine, with those that are not whole yet.
    pub files_from_a_machine: u64,
    /// How much of the disk files leave free.
    pub files_leave_free: u64,
    /// How long received files stay after their message has ended. In the file as `message_ttl`.
    #[serde(deserialize_with = "message_ttl")]
    pub files_kept: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {}: {source}", bark_client::shown::path(path))]
    Read { path: PathBuf, source: io::Error },
    // What is wrong comes with the line of the file.
    #[error(
        "{}:{}",
        bark_client::shown::path(path),
        bark_client::shown::moved_in(message)
    )]
    Wrong { path: PathBuf, message: String },
}

impl Default for Config {
    fn default() -> Self {
        Self {
            listen: None,
            message_ttl: EXPIRY_MAX,
            message_max_bytes: TEXT_MAX,
            mailbox_max_messages: const { NonZeroU32::new(1000).unwrap() },
            forward_hops_max: 8,
            files_max_bytes: bark_files::Limits::default().bytes,
            files_from_a_machine: 4 << 30,
            files_leave_free: 2 << 30,
            files_kept: Duration::from_secs(7 * 24 * 60 * 60),
        }
    }
}

impl Config {
    /// A file that does not exist means the defaults. Any other problem is an error, so that a
    /// mistake in the file never goes unnoticed.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            // A link to nowhere is not a missing file.
            Err(error) if error.kind() == ErrorKind::NotFound && !path.is_symlink() => {
                return Ok(Self::default());
            }
            Err(source) => {
                let path = path.into();
                return Err(ConfigError::Read { path, source });
            }
        };
        toml::from_str(&text).map_err(|error| ConfigError::Wrong {
            path: path.into(),
            message: error.to_string(),
        })
    }
}

impl Config {
    /// What the store may take.
    pub fn limits(&self) -> Limits {
        Limits {
            message_bytes: self.message_max_bytes,
            mailbox_messages: self.mailbox_max_messages.get(),
        }
    }

    /// What the files of one message may be.
    pub fn file_limits(&self) -> bark_files::Limits {
        bark_files::Limits {
            bytes: self.files_max_bytes,
            ..bark_files::Limits::default()
        }
    }
}

fn listen<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<SocketAddr>, D::Error> {
    let text = String::deserialize(deserializer)?;
    let ip = text.parse().map(|ip: IpAddr| SocketAddr::new(ip, PORT));
    let at = ip.or_else(|_| text.parse()).map_err(|_| {
        D::Error::custom(r#"expected an address, such as "192.168.1.5" or "192.168.1.5:7710""#)
    })?;
    if !holds_everywhere(at.ip()) {
        return Err(D::Error::custom(
            "expected one address that others can reach, not `0.0.0.0`, `::` or `fe80::`",
        ));
    }
    if at.port() == 0 || at.port() == u16::MAX {
        return Err(D::Error::custom("expected a port between 1 and 65534"));
    }
    Ok(Some(at))
}

fn message_ttl<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let text = String::deserialize(deserializer)?;
    let time = duration(&text)
        .ok_or_else(|| D::Error::custom(r#"expected a number and s, m, h or d, such as "12h""#))?;
    if time.is_zero() || time > EXPIRY_MAX {
        return Err(D::Error::custom("expected between 1s and 30d"));
    }
    Ok(time)
}

fn files_max_bytes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    match u64::deserialize(deserializer)? {
        0 => Err(D::Error::custom("expected at least 1")),
        most => Ok(most),
    }
}

fn duration(text: &str) -> Option<Duration> {
    let (number, unit) = text.split_at_checked(text.len().checked_sub(1)?)?;
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        "d" => 24 * 60 * 60,
        _ => return None,
    };
    // `parse` would take a plus sign.
    if !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let number: u64 = number.parse().ok()?;
    number.checked_mul(seconds).map(Duration::from_secs)
}

fn forward_hops_max<'de, D: Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    let hops = usize::deserialize(deserializer)?;
    if hops == 0 || hops > HOPS_MAX {
        return Err(D::Error::custom(format!(
            "expected between 1 and {HOPS_MAX}"
        )));
    }
    Ok(hops)
}

fn message_max_bytes<'de, D: Deserializer<'de>>(deserializer: D) -> Result<usize, D::Error> {
    let bytes = usize::deserialize(deserializer)?;
    if bytes == 0 || bytes > TEXT_MAX {
        return Err(D::Error::custom(format!(
            "expected between 1 and {TEXT_MAX}"
        )));
    }
    Ok(bytes)
}
