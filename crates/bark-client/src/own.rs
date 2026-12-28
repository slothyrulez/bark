//! Files of bark's own in the folder of an agent program, which loads them by itself. bark knows such a file by its whole
//! text. Whatever else lies there is somebody's, and stays.

use std::io;
use std::path::Path;

use crate::setup::{AGAIN, Blocker, OTHER_BARK, Unread, is_bark, put};
use crate::{NotRead, read_file, shown};

/// What stands in a text for the path of bark.
const PATH: &str = "\"/the/path/of/bark\"";

/// Longer than any file of bark's own with any path is: then it is not bark's.
const LONGEST_OWN: u64 = 256 * 1024;

/// A file that a bark wrote.
pub struct Script {
    /// The bark that it starts, if it is one that starts a bark.
    pub bark: Option<String>,
    /// It has the text of now.
    pub is_now: bool,
}

impl Script {
    /// By the text of the path. One that starts none is right for every bark.
    fn starts_another(&self, bark: &str) -> bool {
        self.bark.as_deref().is_some_and(|its| its != bark)
    }

    /// Nothing is to do about it for this bark.
    pub fn is_right_for(&self, bark: &str) -> bool {
        self.is_now && !self.starts_another(bark)
    }
}

/// Each text that a bark has written into one file, the one of now first. When it changes, the old one goes to the end
/// of the list: a bark that did not know it any more would leave its own file behind, and take it for somebody else's. One
/// that went out with a release stays there word for word, so take it from the tag, not from the branch that you began on.
pub struct Texts(pub &'static [&'static str]);

impl Texts {
    /// The file for this bark. The path is in it as JSON, which JavaScript reads as the same text, and Python too once
    /// it has put the halves of a character together: no path can end the text and go on as code. What a terminal does
    /// not show is written out, so that a plan shows what is written.
    pub fn render(&self, bark: &str) -> String {
        rendered(self.0[0], bark)
    }

    /// `None` for whatever no bark has written, also if only a sign of it is another one.
    fn parse(&self, file: &[u8]) -> Option<Script> {
        let file = std::str::from_utf8(file).ok()?;
        self.0.iter().enumerate().find_map(|(number, text)| {
            let is_now = number == 0;
            let Some((before, after)) = text.split_once(PATH) else {
                let bark = None;
                return (*text == file).then_some(Script { bark, is_now });
            };
            let path = file.strip_prefix(before)?.strip_suffix(after)?;
            let bark: String = serde_json::from_str(path).ok()?;
            let is_barks = Path::new(&bark).is_absolute() && is_bark(&bark);
            (is_barks && rendered(text, &bark) == file).then_some(Script {
                bark: Some(bark),
                is_now,
            })
        })
    }

    /// What lies in the place of this file.
    pub fn lies(&self, file: &Path) -> Result<Lies, Unread> {
        let is_link = file.is_symlink();
        let text = match read_file(file, LONGEST_OWN) {
            Ok(None) => return Ok(Lies::Nothing),
            Ok(Some(text)) => text,
            Err(NotRead::NotAFile | NotRead::TooLong) => return Ok(Lies::Foreign),
            // Of a file that is not there it says so in another way. So this is a link to nothing.
            Err(NotRead::Failed(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Lies::Foreign);
            }
            Err(NotRead::Failed(error)) => {
                return Err(format!("{} cannot be read: {error}", shown::path(file)).into());
            }
        };
        let its = self.parse(&text);
        Ok(its.map_or(Lies::Foreign, |its| Lies::Own { its, is_link }))
    }

    /// What is to do about this file for this bark.
    pub fn step(&self, file: &Path, bark: &str) -> Result<FileStep, Unread> {
        let (its, is_link) = match self.lies(file)? {
            Lies::Nothing => return Ok(FileStep::Add),
            Lies::Foreign => return Ok(FileStep::Blocked(not_written(file))),
            Lies::Own { its, is_link } => (its, is_link),
        };
        Ok(if its.is_right_for(bark) {
            FileStep::Keep
        } else if is_link {
            // What it leads to may be in a repository of its user, and a file in the place of the link would come
            // apart from it.
            FileStep::Blocked(Blocker {
                what: format!("{} is a link", shown::path(file)),
                then: format!("take it away{AGAIN}"),
            })
        } else if its.starts_another(bark) {
            let (now, was) = OTHER_BARK;
            FileStep::Replace(now, was)
        } else {
            FileStep::Replace("has an older text", "had an older text")
        })
    }
}

fn rendered(text: &str, bark: &str) -> String {
    let path = serde_json::Value::from(bark).to_string();
    text.replacen(PATH, &shown::json(&path), 1)
}

/// What lies in the place of a file of bark's.
pub enum Lies {
    Nothing,
    Own {
        its: Script,
        /// It is behind a link.
        is_link: bool,
    },
    /// Not what bark writes, or no file at all.
    Foreign,
}

/// What a setup does about a file of bark's.
pub enum FileStep {
    Keep,
    Add,
    /// With what is there now, and what was there.
    Replace(&'static str, &'static str),
    Blocked(Blocker),
}

impl FileStep {
    /// Writes the file, if that is to do, and says of what it took the place.
    pub fn carry_out(&self, file: &Path, text: &str) -> Result<String, String> {
        if matches!(self, Self::Keep) {
            return Ok(String::new());
        }
        put(file, text, 0o600)?;
        Ok(match self {
            Self::Replace(_, was) => {
                format!("It took the place of a file of bark that {was}.\n")
            }
            _ => String::new(),
        })
    }
}

/// About something else in the place of a file of bark's.
pub fn not_written(file: &Path) -> Blocker {
    Blocker {
        what: format!("{} is not as bark writes it", shown::path(file)),
        // Not another name: the agent program may load it under that too.
        then: format!("move it out of that folder{AGAIN}"),
    }
}
