use std::fmt;
use std::io;

use rustix::io::Errno;

use crate::FileNameError;

/// What is wrong. It holds no name, so it may go into a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Fault {
    #[error("{0}")]
    Name(#[from] FileNameError),
    #[error("it is not in the folder that the session works in")]
    Outside,
    #[error(
        "the session works in the home folder or in one above it: start the session in a project's folder"
    )]
    TooWide,
    #[error(
        "the home folder is not known, so nobody can tell whether the session works in it: `HOME` has to name it"
    )]
    NoHome,
    #[error("it is in a folder of bark")]
    Own,
    #[error("a name that begins with a dot is not sent: a copy under another name can be")]
    Hidden,
    #[error("it is a link")]
    Link,
    #[error("it is neither a file nor a folder")]
    Special,
    #[error("it is not there")]
    Missing,
    #[error("it cannot be read: {0}")]
    Unreadable(io::ErrorKind),
    #[error("it changed while bark read it")]
    Changed,
    #[error("it is not the file that was offered: its size or what is in it is different")]
    Different,
    #[error("something else is in its place already")]
    Taken,
    #[error("somebody takes the files of this message already")]
    Busy,
    #[error("the folders for files that arrive are not on one disk")]
    TwoDisks,
    #[error("there is no room for it now")]
    NoRoom,
    #[error("it cannot be written: {0}")]
    Unwritable(io::ErrorKind),
    #[error("another file has the same name where large and small letters are the same")]
    Same,
    #[error("there is no file in it")]
    Nothing,
    #[error("more than {most} files")]
    TooMany { most: usize },
    #[error("the names of the files have more than {most} bytes in all")]
    LongNames { most: usize },
    #[error("more than {most} folders")]
    TooManyFolders { most: usize },
    #[error("more than {most} files and folders to look at")]
    TooMuchToWalk { most: usize },
    #[error("more than {most} bytes in all")]
    TooLarge { most: u64 },
}

impl Fault {
    /// Whether it says nothing of the file, and may be over soon: no more files can be open, there is no memory, or the
    /// disk failed.
    pub fn is_passing(self) -> bool {
        let mut kinds = PASSING.map(|it| io::Error::from(it).kind()).into_iter();
        matches!(self, Self::Unreadable(kind) if kinds.any(|it| it == kind))
    }
}

/// These say nothing of a file: no more can be open, there is no memory, or the disk failed.
const PASSING: [Errno; 4] = [Errno::MFILE, Errno::NFILE, Errno::NOMEM, Errno::IO];

pub(crate) fn is_passing(error: &io::Error) -> bool {
    Errno::from_io_error(error).is_some_and(|it| PASSING.contains(&it))
}

/// The first fault that was found. One is enough: then nothing is sent, or nothing is taken.
///
/// `Display` and `Debug` leave out which file it was.
#[derive(Clone, PartialEq, Eq)]
pub struct Refusal {
    fault: Fault,
    at: Option<String>,
}

impl Refusal {
    pub(crate) fn new(fault: impl Into<Fault>, at: impl Into<String>) -> Self {
        Self {
            fault: fault.into(),
            at: Some(at.into()),
        }
    }

    pub fn fault(&self) -> Fault {
        self.fault
    }

    /// Which file or folder, for the agent that asked. It is as it was found: it may hold any character, and
    /// be of any length.
    pub fn at(&self) -> Option<&str> {
        self.at.as_deref()
    }
}

impl From<Fault> for Refusal {
    fn from(fault: Fault) -> Self {
        Self { fault, at: None }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fault.fmt(f)
    }
}

impl fmt::Debug for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Refusal").field(&self.fault).finish()
    }
}

impl std::error::Error for Refusal {}
