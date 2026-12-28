use std::fmt;
use std::str::FromStr;

use bark_proto::{is_hard_to_read, is_invisible};

/// The most bytes a name may have, with its folders.
pub const FILE_NAME_MAX: usize = 1024;
/// The most bytes between two slashes: no file system of Linux or a Mac takes more.
pub const PART_MAX: usize = 255;
/// The file and the folders that it lies in. Whoever deletes them holds each of them open, and a Mac gives a program
/// 256 open files.
pub const DEPTH_MAX: usize = 64;

/// Why a text is not the name of a file. It says nothing of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FileNameError {
    #[error("the name is empty, or a part of it is")]
    Empty,
    #[error("a name has at most {FILE_NAME_MAX} bytes, and at most {PART_MAX} between two slashes")]
    TooLong,
    #[error("a name has at most {DEPTH_MAX} parts with a slash between them")]
    TooDeep,
    #[error("the name leads out of its folder")]
    Leads,
    #[error(
        "the name has a backslash or a character that cannot be seen, as some emoji have: rename it"
    )]
    Character,
    #[error(
        "some agent programs cannot read a file with such a name: a part of it ends in a dot or a space or has a ~ with a \
         digit after it, or it ends like a device of Windows, such as .con. Rename it"
    )]
    HardToRead,
    #[error("the name is not UTF-8")]
    NotText,
}

/// The name of a file as a message has it: with its folders, a slash between them, and below the folder that
/// it is put into. Printing it for debugging gives its size only.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FileName(String);

impl FileName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for FileName {
    type Err = FileNameError;

    fn from_str(text: &str) -> Result<Self, FileNameError> {
        if text.len() > FILE_NAME_MAX {
            return Err(FileNameError::TooLong);
        }
        if text.starts_with('/') {
            return Err(FileNameError::Leads);
        }
        if text.split('/').count() > DEPTH_MAX {
            return Err(FileNameError::TooDeep);
        }
        for part in text.split('/') {
            match part {
                "" => return Err(FileNameError::Empty),
                "." | ".." => return Err(FileNameError::Leads),
                _ if part.len() > PART_MAX => return Err(FileNameError::TooLong),
                _ if part.chars().any(is_unseen) => return Err(FileNameError::Character),
                _ => {}
            }
        }
        if is_hard_to_read(text) {
            return Err(FileNameError::HardToRead);
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Debug for FileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileName({} bytes)", self.0.len())
    }
}

fn is_unseen(char: char) -> bool {
    let ends_a_line = matches!(char, '\u{2028}' | '\u{2029}');
    char == '\\' || char.is_control() || ends_a_line || is_invisible(char)
}
