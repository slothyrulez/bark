use std::fmt;
use std::str::FromStr;

/// The most bytes a name may have, with its folders.
pub const FILE_NAME_MAX: usize = 1024;
/// The most bytes between two slashes: no file system of Linux or a Mac takes more.
pub const PART_MAX: usize = 255;

/// Why a text is not the name of a file. It says nothing of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FileNameError {
    #[error("the name is empty, or a part of it is")]
    Empty,
    #[error("a name has at most {FILE_NAME_MAX} bytes, and at most {PART_MAX} between two slashes")]
    TooLong,
    #[error("the name leads out of its folder")]
    Leads,
    #[error("a name holds no backslash and no character that cannot be seen")]
    Character,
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
        for part in text.split('/') {
            match part {
                "" => return Err(FileNameError::Empty),
                "." | ".." => return Err(FileNameError::Leads),
                _ if part.len() > PART_MAX => return Err(FileNameError::TooLong),
                _ if part.chars().any(is_unseen) => return Err(FileNameError::Character),
                _ => {}
            }
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Debug for FileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileName({} bytes)", self.0.len())
    }
}

/// Unicode 17, `Default_Ignorable_Code_Point`: what is not displayed. It has the marks that turn the
/// direction of a text, and the tag characters that hide a whole text in another. And the marks for
/// annotations.
/// `bark` has the same list for the text of a message.
fn is_unseen(char: char) -> bool {
    char == '\\'
        || char.is_control()
        || matches!(
            char,
                '\u{2028}' | '\u{2029}'
                | '\u{ad}'
                | '\u{34f}'
                | '\u{61c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{17b4}'..='\u{17b5}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff0}'..='\u{fffb}'
                | '\u{1bca0}'..='\u{1bca3}'
                | '\u{1d173}'..='\u{1d17a}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}
