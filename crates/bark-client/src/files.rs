//! The files of an agent program, which an extension reads: they are another program's, and a user's, and
//! may be anything.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::os::unix::ffi::OsStrExt as _;
use std::path::Path;

use rustix::fs::{Mode, OFlags, open};
use rustix::io::Errno;

/// Why a file was not read.
#[derive(Debug)]
pub enum NotRead {
    /// A folder, a pipe, a device. Also behind a link.
    NotAFile,
    /// It holds more than was asked for.
    TooLong,
    Failed(io::Error),
}

/// Whether the two lead to one file: the same path, or a link to it, or a path through a link to a folder.
/// Only full paths say that: another one would be looked for from the folder of this program, and an agent
/// program starts bark from its own. Where one of them cannot be looked at, they are not known to be the same.
///
/// A second name of the file is not the same: what lies next to it is not what lies next to the first, and
/// a program may need what lies beside it, as bark needs its extensions.
///
/// For saying how things stand. What a program takes for its own entry, writes or removes is the text.
pub fn same_file(one: &Path, other: &Path) -> bool {
    // A path that goes on after the name of a file, with `/` or `/.`, starts no program. A Mac finds the file by
    // it all the same.
    let ends_with_its_name = |path: &Path| {
        let name = path.file_name().unwrap_or_default().as_bytes();
        !name.is_empty() && path.as_os_str().as_bytes().ends_with(name)
    };
    let names = |path: &Path| path.is_absolute() && ends_with_its_name(path);
    let real = |path: &Path| fs::canonicalize(path).ok().filter(|_| names(path));
    real(one).is_some_and(|one| Some(one) == real(other))
}

/// Whether a path in a file of an agent program names the program that asks about it: by the same text, or
/// because both lead to one file. The text counts also where there is no file to look at.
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
    // Without waiting: who opens a pipe otherwise waits for somebody to write to it.
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let opened = match open(file, flags, Mode::empty()) {
        Ok(opened) => File::from(opened),
        Err(Errno::NOENT) if !file.is_symlink() => return Ok(None),
        // Some things that are no file cannot be opened at all, as a socket.
        Err(_) if fs::metadata(file).is_ok_and(|it| !it.is_file()) => {
            return Err(NotRead::NotAFile);
        }
        Err(error) => return Err(NotRead::Failed(error.into())),
    };
    // Looked at when it is open, and not before: what is under the name may change between the two.
    let length = match opened.metadata() {
        Ok(it) if !it.is_file() => return Err(NotRead::NotAFile),
        Ok(it) if it.len() > most => return Err(NotRead::TooLong),
        Ok(it) => it.len(),
        Err(error) => return Err(NotRead::Failed(error)),
    };
    // One byte more shows a file that has grown since.
    let room = usize::try_from(length)
        .unwrap_or_default()
        .saturating_add(1);
    let mut text = Vec::with_capacity(room);
    let read = opened.take(most.saturating_add(1)).read_to_end(&mut text);
    match read {
        Err(error) => Err(NotRead::Failed(error)),
        Ok(_) if u64::try_from(text.len()).is_ok_and(|length| length > most) => {
            Err(NotRead::TooLong)
        }
        Ok(_) => Ok(Some(text)),
    }
}

/// Why it cannot be said what a file holds, for after its path.
pub struct NoTable {
    pub why: String,
    /// The system does not let bark read it, so it may hold anything.
    pub is_unread: bool,
}

impl NoTable {
    fn because(why: String) -> Self {
        let is_unread = false;
        Self { why, is_unread }
    }
}

impl From<&str> for NoTable {
    fn from(why: &str) -> Self {
        Self::because(why.into())
    }
}

/// What a file in the folder of an agent program holds, if it is there.
///
/// Only a file is read, and only as far as such a file is ever long: a pipe under that name would never end,
/// and a start of a file is not what it holds.
pub fn table(
    file: &Path,
    longest: u64,
    agent: &str,
) -> std::result::Result<Option<toml::Table>, NoTable> {
    let text = match read_file(file, longest) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(None),
        Err(NotRead::NotAFile) => return Err("is not a file".into()),
        Err(NotRead::TooLong) => {
            return Err(NoTable::because(format!(
                "is too long for a file of {agent}"
            )));
        }
        Err(NotRead::Failed(error)) => {
            return Err(NoTable {
                why: format!("cannot be read ({error})"),
                is_unread: true,
            });
        }
    };
    let text = String::from_utf8(text).map_err(|_| "is not TOML")?;
    Ok(Some(text.parse().map_err(|_| "is not TOML")?))
}
