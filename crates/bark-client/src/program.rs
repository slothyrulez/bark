//! Where a program of somebody else is, such as the agent program of an extension.

use std::ffi::OsStr;
use std::path::PathBuf;

use rustix::fs::{Access, access};

/// The file that this `PATH` names for a program: the first one with that name that this user may run, in a part
/// that is a full path. As the `PATH` names it, so a link stays the link: many programs look at the name that they were
/// started by.
///
/// An empty part stands for the folder that this runs in, and so does a part that is no full path. Both are
/// passed over: what lies there is whatever the folder holds that somebody stands in, such as the repository of
/// somebody else, and that is nobody's agent program. For the same reason an extension looks once and starts the
/// file that this gave it, by its path. The system would look again for a bare name, and take those parts too.
///
/// A file that somebody else may run and this user may not is passed over for the next one, as the system does
/// it. `bark-claude` and `bark-codex` use this, and an extension for another agent program can.
pub fn on_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    // A folder may be "run" as well, which is to go into it.
    let runs = |file: &PathBuf| file.is_file() && access(file, Access::EXEC_OK).is_ok();
    let folders = std::env::split_paths(path?).filter(|folder| folder.is_absolute());
    folders.map(|folder| folder.join(name)).find(runs)
}
