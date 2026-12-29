//! What Claude Code writes about sessions that move to the background. Such a session goes on in another
//! process, with another id, and the one in the terminal stays as its window. These files are described
//! nowhere, so whatever does not look as expected means that nothing is known. `title.rs` of `bark-claude` reads the same
//! files, for the name of a session.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use bark_node::Process;
use serde::Deserialize;

use crate::claude::conversation;

/// More than such a file has.
const FILE_MAX: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Window {
    kind: String,
    pid: i32,
    proc_start: Option<String>,
    /// The job in which its session goes on.
    parked_job_id: String,
}

/// The process that only shows this session now, if it has moved to the background.
pub fn window() -> Option<Process> {
    let job = PathBuf::from(std::env::var_os("CLAUDE_JOB_DIR")?);
    let id = job.file_name()?.to_str()?;
    // What the session starts has the same variable, but is no part of it.
    if conversation()?.split('-').next() != Some(id) {
        return None;
    }
    // Not `claude_folder`: the program that started this one may not know of another folder.
    let sessions = job.parent()?.parent()?.join("sessions");
    let files = std::fs::read_dir(sessions).ok()?.flatten();
    let windows = files.filter_map(|file| read(&file.path()));
    let mut windows = windows.filter(|window| window.parked_job_id == id);
    let window = windows.next().filter(|_| windows.next().is_none())?;
    Some(Process {
        pid: window.pid,
        started: window.proc_start?.parse().ok()?,
    })
}

/// The job in which the session of this process goes on, if it has moved away and is only shown here now.
pub fn moved_to() -> Option<String> {
    let file = format!("sessions/{}.json", std::os::unix::process::parent_id());
    Some(read(&claude_folder()?.join(file))?.parked_job_id)
}

fn claude_folder() -> Option<PathBuf> {
    let own = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|folder| !folder.is_empty());
    own.map(PathBuf::from)
        .or_else(|| Some(std::env::home_dir()?.join(".claude")))
}

/// `None` also for a session that is no window.
fn read(file: &Path) -> Option<Window> {
    if file.extension()? != "json" {
        return None;
    }
    let mut text = Vec::new();
    let file = File::open(file).ok()?;
    file.take(FILE_MAX).read_to_end(&mut text).ok()?;
    let window: Window = serde_json::from_slice(&text).ok()?;
    (window.kind == "interactive").then_some(window)
}
