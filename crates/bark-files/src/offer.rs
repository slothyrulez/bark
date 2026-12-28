use std::collections::HashSet;

use crate::folder::above;
use crate::{Fault, FileName, Refusal};

/// How much one message may take along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub files: usize,
    /// Of all files together.
    pub bytes: u64,
    /// Bytes in the names of all files together. They go with the message, beside its text.
    pub names: usize,
    /// All that the files lie in, at any depth. A short name can go through many.
    pub folders: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            files: 1000,
            bytes: 1024 * 1024 * 1024,
            names: 128 * 1024,
            folders: 2000,
        }
    }
}

/// Whether files with these names and sizes may be put into one folder. Nothing of it is believed: it may come
/// from another machine, and it is read only until the first fault.
pub fn check<'a>(
    files: impl IntoIterator<Item = (&'a str, u64)>,
    limits: &Limits,
) -> Result<Vec<FileName>, Refusal> {
    let mut count = Count::default();
    let mut together = Together::default();
    let mut names = Vec::new();
    for (text, bytes) in files {
        let refused = |fault: Fault| Refusal::new(fault, text);
        count.add(text, bytes, limits).map_err(refused)?;
        let name = text.parse().map_err(|error| Refusal::new(error, text))?;
        together.add(&name, limits).map_err(refused)?;
        names.push(name);
    }
    if names.is_empty() {
        return Err(Fault::Nothing.into());
    }
    Ok(names)
}

/// What the files so far have together.
#[derive(Default)]
pub(crate) struct Count {
    files: usize,
    bytes: u64,
    names: usize,
}

impl Count {
    pub(crate) fn add(&mut self, name: &str, bytes: u64, limits: &Limits) -> Result<(), Fault> {
        self.files += 1;
        self.bytes = self.bytes.saturating_add(bytes);
        self.names = self.names.saturating_add(name.len());
        if self.files > limits.files {
            return Err(Fault::TooMany { most: limits.files });
        }
        if self.bytes > limits.bytes {
            return Err(Fault::TooLarge { most: limits.bytes });
        }
        if self.names > limits.names {
            return Err(Fault::LongNames { most: limits.names });
        }
        Ok(())
    }
}

/// The names in one folder, as a file system sees them for which large and small letters are the same.
#[derive(Default)]
pub(crate) struct Together {
    files: HashSet<String>,
    folders: HashSet<String>,
}

impl Together {
    pub(crate) fn add(&mut self, name: &FileName, limits: &Limits) -> Result<(), Fault> {
        let name = folded(name.as_str());
        if self.folders.contains(&name) || above(&name).any(|folder| self.files.contains(folder)) {
            return Err(Fault::Same);
        }
        for folder in above(&name) {
            if !self.folders.contains(folder) {
                if self.folders.len() >= limits.folders {
                    return Err(Fault::TooManyFolders {
                        most: limits.folders,
                    });
                }
                self.folders.insert(folder.to_owned());
            }
        }
        match self.files.insert(name) {
            true => Ok(()),
            false => Err(Fault::Same),
        }
    }
}

/// A text without the difference between large and small letters. First up and then down: `ß` and `SS` are the
/// same, and so are the two small forms of `Σ`. And then again, for `ẞ`: it has `ß` below it.
pub(crate) fn folded(text: &str) -> String {
    let once = |text: &str| {
        let up = text.chars().flat_map(char::to_uppercase);
        up.flat_map(char::to_lowercase).collect::<String>()
    };
    once(&once(text))
}
