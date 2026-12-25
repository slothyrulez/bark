//! The files of an agent program, which an extension reads: they are another program's, and a user's, and
//! may be anything.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

/// Why a file was not read.
#[derive(Debug)]
pub enum NotRead {
    /// A folder, a pipe, a device. Also behind a link.
    NotAFile,
    /// It holds more than was asked for.
    TooLong,
    Failed(io::Error),
}

/// Whether the two are names of one file: the same path, a link to it, or a second name for it. Only full
/// paths say that: another one would be looked for from the folder of this program, and an agent program
/// starts bark from its own. Where one of them cannot be looked at, they are not known to be the same.
///
/// For saying how things stand. What a program takes for its own entry, writes or removes is the text.
pub fn same_file(one: &Path, other: &Path) -> bool {
    let file = |path: &Path| {
        let file = fs::metadata(path).ok().filter(|_| path.is_absolute())?;
        Some((file.dev(), file.ino()))
    };
    file(one).is_some_and(|one| Some(one) == file(other))
}

/// Whether a path in a file of an agent program names the program that asks about it: by the same text, or
/// because both are names of one file. The text counts also where there is no file to look at.
///
/// For saying how things stand, as `same_file` is.
pub fn same_program(named: &str, asks: &str) -> bool {
    named == asks || same_file(Path::new(named), Path::new(asks))
}

/// What a file holds, or `None` if there is none. A link to nothing is an error: something was meant to be
/// there.
///
/// Only a file, and at most `most` bytes of it: a pipe under that name would never end, and neither would a
/// link to one. Nothing that asks for a report may wait. And never the start of a longer one: whoever
/// writes the file back would write less than was there.
pub fn read_file(file: &Path, most: u64) -> Result<Option<Vec<u8>>, NotRead> {
    // Looked at before it is opened: who opens a pipe waits for somebody to write to it.
    let length = match fs::metadata(file) {
        Ok(it) if !it.is_file() => return Err(NotRead::NotAFile),
        Ok(it) if it.len() > most => return Err(NotRead::TooLong),
        Ok(it) => it.len(),
        // Opening it says why.
        Err(_) => 0,
    };
    let text = File::open(file).and_then(|file| {
        // One byte more shows a file that has grown since.
        let room = usize::try_from(length)
            .unwrap_or_default()
            .saturating_add(1);
        let mut text = Vec::with_capacity(room);
        file.take(most.saturating_add(1)).read_to_end(&mut text)?;
        Ok(text)
    });
    match text {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !file.is_symlink() => Ok(None),
        Err(error) => Err(NotRead::Failed(error)),
        Ok(text) if u64::try_from(text.len()).is_ok_and(|length| length > most) => {
            Err(NotRead::TooLong)
        }
        Ok(text) => Ok(Some(text)),
    }
}
