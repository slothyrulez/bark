//! What the node has to say. In the foreground it goes to the terminal, in the background to a file.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::sync::OnceLock;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rustix::fs::{OFlags, fcntl_setfl, fstat, ftruncate};
use rustix::stdio::{dup2_stderr, stderr};

use crate::{Folders, open_private};

const FULL: u64 = 1024 * 1024;

/// The file, or why there is none. Unset in the foreground.
pub static FILE: OnceLock<Result<String, String>> = OnceLock::new();

/// From now on it goes to the file, also the words of a crash. A full one becomes the old one. Only
/// the node that has the lock may do this. Without a file it goes on in silence, and `bark status` says
/// why.
pub fn log_to_file(folders: &Folders) {
    #[expect(
        clippy::disallowed_methods,
        reason = "it goes to `bark`, which hides it in a report and writes it out in the status"
    )]
    let path = folders.log().display().to_string();
    let _ = FILE.set(match open(folders) {
        Ok(()) => Ok(path),
        Err(error) => {
            // Whoever started the node may wait until nobody holds the other end.
            if let Ok(null) = File::options().write(true).open("/dev/null") {
                let _ = dup2_stderr(null);
            }
            Err(format!("{path}: {error}"))
        }
    });
}

fn open(folders: &Folders) -> io::Result<()> {
    let path = folders.log();
    let mut file = open_private(&path)?;
    if file.metadata()?.len() > FULL {
        fs::rename(&path, folders.old_log())?;
        file = open_private(&path)?;
    }
    fcntl_setfl(&file, OFlags::APPEND)?;
    dup2_stderr(&file)?;
    Ok(())
}

pub fn log(text: &str) {
    // It begins again in the same file: there may be no room for another one, or too many are open.
    if matches!(FILE.get(), Some(Ok(_)))
        && fstat(stderr()).is_ok_and(|file| u64::try_from(file.st_size).unwrap_or(0) > FULL)
    {
        let _ = ftruncate(stderr(), 0);
    }
    let now = Timestamp::now().to_zoned_datetime(TimeZone::system());
    // With the offset, because without a file to spare the time zone cannot be read, and it is UTC.
    let now = now.strftime("%Y-%m-%d %H:%M:%S%:z");
    // Whoever started the node may have closed the other end, and the disk may be full.
    let _ = writeln!(io::stderr(), "{now} bark node: {text}");
}
