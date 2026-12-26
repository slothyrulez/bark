//! Which Claude Code session a client belongs to. The kernel says which process is on the other side
//! of the socket, and its parents lead to the session.

use std::ffi::OsString;

use serde::{Deserialize, Serialize};

/// One run of a program. The system uses a pid again, but not with the same start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Process {
    pub pid: i32,
    /// On Linux in clock ticks since the system started, as `/proc/<pid>/stat` has it. On a Mac in
    /// seconds since 1970.
    pub started: u64,
}

impl Process {
    pub fn with(pid: i32) -> Option<Self> {
        look(pid).map(|(process, _)| process)
    }

    /// Claude Code starts the MCP server itself.
    pub fn parent(of: i32) -> Option<Self> {
        let (_, parent) = look(of)?;
        look(parent).map(|(process, _)| process)
    }

    /// A hook says which session it is from. That holds only if the session started it, also through
    /// other processes such as a shell.
    pub fn above(claimed: i32, below: i32) -> Option<Self> {
        let (_, mut pid) = look(below)?;
        // Everybody is below 1.
        while pid > 1 {
            let (process, parent) = look(pid)?;
            if pid == claimed {
                return Some(process);
            }
            pid = parent;
        }
        None
    }

    pub fn runs(self) -> bool {
        look(self.pid).is_some_and(|(now, _)| now == self)
    }

    /// What it was started with, the name of the program first. Nothing when that cannot be read, as in the first
    /// moment of a program.
    ///
    /// On a Mac an empty argument is missing, and for each of those a variable of its environment may stand at the
    /// end, with its value: sysinfo counts the empty one and does not give it. Such a value may be a secret, so
    /// nobody may show or log what this returns.
    pub fn arguments(self) -> Option<Vec<OsString>> {
        let arguments = arguments(self.pid)?;
        // Read first: by now the pid may be somebody else's.
        (self.runs() && !arguments.is_empty()).then_some(arguments)
    }

    /// Whether its input is a terminal, so that somebody may sit there. On a Mac bark cannot see that, and this
    /// says yes.
    pub fn reads_a_terminal(self) -> bool {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt as _;
            let input = std::fs::read_link(format!("/proc/{}/fd/0", self.pid));
            let is_one = |name: &[u8]| {
                ["/dev/pts/", "/dev/tty", "/dev/console"]
                    .iter()
                    .any(|terminal| name.starts_with(terminal.as_bytes()))
            };
            input.is_ok_and(|input| is_one(input.as_os_str().as_bytes()))
        }
        #[cfg(target_os = "macos")]
        true
    }
}

/// Whether that process started this one, also through others, and still runs.
pub fn started_by(pid: i32) -> bool {
    let own = i32::try_from(std::process::id());
    own.is_ok_and(|own| Process::above(pid, own).is_some())
}

/// A process that is there, and its parent.
#[cfg(target_os = "linux")]
fn look(pid: i32) -> Option<(Process, i32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name before this may hold anything, also a `)`.
    let (_, rest) = stat.rsplit_once(") ")?;
    let mut fields = rest.split(' ');
    // It has ended, and its parent has not asked how.
    if fields.next()? == "Z" {
        return None;
    }
    let parent = fields.next()?.parse().ok()?;
    let started = fields.nth(17)?.parse().ok()?;
    Some((Process { pid, started }, parent))
}

#[cfg(target_os = "linux")]
fn arguments(pid: i32) -> Option<Vec<OsString>> {
    use std::os::unix::ffi::OsStringExt as _;
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    // Each of them ends with a zero.
    let line = line.strip_suffix(&[0])?;
    let each = line.split(|byte| *byte == 0);
    Some(each.map(|it| OsString::from_vec(it.into())).collect())
}

#[cfg(target_os = "macos")]
fn arguments(pid: i32) -> Option<Vec<OsString>> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let id = Pid::from_u32(pid.try_into().ok()?);
    let mut system = System::new().ok()?;
    let its_arguments = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[id]), true, its_arguments);
    Some(system.process(id)?.cmd().to_vec())
}

/// A process that is there, and its parent.
#[cfg(target_os = "macos")]
fn look(pid: i32) -> Option<(Process, i32)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
    let id = Pid::from_u32(pid.try_into().ok()?);
    let mut system = System::new().ok()?;
    let nothing_more = ProcessRefreshKind::nothing();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[id]), true, nothing_more);
    let found = system.process(id)?;
    if found.status() == ProcessStatus::Zombie {
        return None;
    }
    let parent = found.parent().map_or(0, Pid::as_u32);
    let started = found.start_time();
    Some((Process { pid, started }, parent.try_into().ok()?))
}
