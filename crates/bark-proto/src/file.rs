use std::fmt;
use std::str::FromStr;

use data_encoding::HEXLOWER;
use serde::{Deserialize, Serialize};

use crate::keys::from_hex;

/// What a message says of one file that goes with it. Nobody has looked at it: who takes it checks the name and the size
/// first, and the hash when the file is there.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SentFile {
    /// With the folders that it lies in, from the one on that its author works in.
    pub name: String,
    pub bytes: u64,
    pub hash: FileHash,
}

/// The name of a file is like the text of a message: it does not belong in a log.
impl fmt::Debug for SentFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { name, bytes, hash } = self;
        let name = name.len();
        write!(f, "SentFile(name of {name} bytes, {bytes} bytes, {hash})")
    }
}

/// The BLAKE3 hash of a whole file.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileHash([u8; 32]);

/// The text is not the hash of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not the hash of a file")]
pub struct FileHashError;

impl FileHash {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl From<[u8; 32]> for FileHash {
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl FromStr for FileHash {
    type Err = FileHashError;

    /// Accepts the one spelling that `Display` writes.
    fn from_str(text: &str) -> Result<Self, FileHashError> {
        from_hex(text).map(Self).ok_or(FileHashError)
    }
}

impl fmt::Display for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&HEXLOWER.encode(&self.0))
    }
}

impl fmt::Debug for FileHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileHash({self})")
    }
}

/// Whether some agent programs cannot read a file with this path, with a slash between its parts. Claude Code asks its user
/// about such a file, also where the user has allowed it, because on Windows it could be another name for another file. A
/// space at the end it cuts off, and then it finds no file. This is what was measured, others may have more.
pub fn is_hard_to_read(path: &str) -> bool {
    let is_space = |it: char| it.is_whitespace() || it == '\u{feff}';
    let ends = |part: &str| part.ends_with(|it: char| it == '.' || is_space(it));
    let is_digit = |it: char| it.is_ascii_digit();
    let is_short = path
        .split('~')
        .skip(1)
        .any(|rest| rest.starts_with(is_digit));
    is_short || path.split('/').any(ends) || ends_as_a_device(path)
}

/// Only the end of the whole path counts. In a folder with such a name files can be read.
fn ends_as_a_device(path: &str) -> bool {
    let Some((_, end)) = path.rsplit_once('.') else {
        return false;
    };
    let end = end.to_ascii_lowercase();
    let is_numbered = |of| {
        let number = end.strip_prefix(of).unwrap_or_default();
        matches!(number.as_bytes(), [b'1'..=b'9'])
    };
    matches!(end.as_str(), "con" | "prn" | "aux" | "nul")
        || is_numbered("com")
        || is_numbered("lpt")
}
