//! Where a program of somebody else is, such as the agent program of an extension.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

/// The file that this `PATH` names for a program: the first one with that name that may be run, in a part that is
/// a full path. As the `PATH` names it, so a link stays the link: many programs look at the name that they were
/// started by.
///
/// An empty part stands for the folder that this runs in, and so does a part that is no full path. Both are
/// passed over: what lies there is whatever the folder holds that somebody stands in, such as the repository of
/// somebody else, and that is nobody's agent program. For the same reason an extension looks once and starts the
/// file that this gave it, by its path. The system would look again for a bare name, and take those parts too.
///
/// Whether this user is the one who may run the file, the system says when it is started. `bark-claude` and
/// `bark-codex` use this, and an extension for another agent program can.
pub fn on_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let runs = |file: &PathBuf| {
        let runs = |file: fs::Metadata| file.is_file() && file.permissions().mode() & 0o111 != 0;
        fs::metadata(file).is_ok_and(runs)
    };
    let folders = std::env::split_paths(path?).filter(|folder| folder.is_absolute());
    folders.map(|folder| folder.join(name)).find(runs)
}
