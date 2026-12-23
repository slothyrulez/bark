//! What Claude Code writes about sessions that move to the background. It goes on in another process,
//! with another id, and the one in the terminal stays as its window. These files are described nowhere, so
//! whatever does not look as expected means that nothing is known.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use bark_node::Process;
use serde::Deserialize;

use crate::hook::conversation;

/// More than such a file has.
const FILE_MAX: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    pid: i32,
    proc_start: Option<String>,
    kind: String,
    /// In a terminal: the job in which its session goes on.
    parked_job_id: Option<String>,
}

/// The process that only shows this session now, if it has moved to the background.
pub fn window() -> Option<Process> {
    let job = PathBuf::from(std::env::var_os("CLAUDE_JOB_DIR")?);
    let id = job.file_name()?.to_str()?;
    // What the session starts has the same variable, but is no part of it.
    let conversation = conversation()?;
    if conversation.split('-').next() != Some(id) {
        return None;
    }
    let sessions = job.parent()?.parent()?.join("sessions");
    let files = std::fs::read_dir(sessions).ok()?.flatten();
    let mut windows = files.filter_map(|file| {
        let session = read(&file.path())?;
        let is_it = session.kind == "interactive" && session.parked_job_id.as_deref() == Some(id);
        is_it.then_some(session)
    });
    let window = windows.next().filter(|_| windows.next().is_none())?;
    Some(Process {
        pid: window.pid,
        started: window.proc_start?.parse().ok()?,
    })
}

/// Whether the session has moved away from this process, which only shows it now.
pub fn is_window() -> bool {
    let folder = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from);
    let folder = folder.or_else(|| Some(Path::new(&std::env::var_os("HOME")?).join(".claude")));
    let file = format!("{}.json", std::os::unix::process::parent_id());
    let session = folder.and_then(|folder| read(&folder.join("sessions").join(file)));
    session.is_some_and(|session| session.kind == "interactive" && session.parked_job_id.is_some())
}

fn read(file: &Path) -> Option<Session> {
    if file.extension()? != "json" {
        return None;
    }
    let mut text = Vec::new();
    let file = File::open(file).ok()?;
    file.take(FILE_MAX).read_to_end(&mut text).ok()?;
    serde_json::from_slice(&text).ok()
}
