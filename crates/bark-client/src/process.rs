//! Which Claude Code session a client belongs to. The kernel says which process is on the other side
//! of the socket, and its parents lead to the session.

use std::sync::OnceLock;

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

    /// Whether the system says that it has ended. Not the contrary of `runs`: when the node cannot look, nobody
    /// knows, and that is `false`. Only for processes of the own user: `/proc` may hide those of others.
    #[cfg(target_os = "linux")]
    pub fn has_ended(self) -> bool {
        use rustix::io::Errno;
        let its = std::fs::read_to_string(format!("/proc/{}/stat", self.pid));
        match its {
            Ok(stat) => read(self.pid, &stat).is_none_or(|(now, _)| now != self),
            // The second one comes when it ends while somebody reads.
            Err(why) => matches!(Errno::from_io_error(&why), Some(Errno::NOENT | Errno::SRCH)),
        }
    }

    /// The same. Not with `kill`: that finds one also after its end, until its parent has asked how it ended.
    #[cfg(target_os = "macos")]
    pub fn has_ended(self) -> bool {
        use rustix::io::Errno;
        use rustix::process::{Pid, getpgid};
        match find(self.pid) {
            Some((now, _, is_zombie)) => is_zombie || now != self,
            // 0 and less are no process, but a group of them.
            None if self.pid <= 0 => true,
            None => {
                Pid::from_raw(self.pid).is_some_and(|its| getpgid(Some(its)) == Err(Errno::SRCH))
            }
        }
    }

    /// For one that has ended, whichever it was. No process has this pid.
    pub const ENDED: Self = Self {
        pid: -1,
        started: 0,
    };
}

/// Who had a mailbox last, as it is kept for longer than the system may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holder {
    /// The process that lasts as long as the session.
    pub session: Process,
    /// The MCP server that had the mailbox for it. One session may start several, one after the other or side
    /// by side. `None` if that is not known.
    pub server: Option<Process>,
}

impl Holder {
    /// Whoever it was, it has ended.
    pub const ENDED: Self = Self {
        session: Process::ENDED,
        server: None,
    };

    pub fn stored(self) -> String {
        let Self { session, server } = self;
        let system = this_start().map(str::to_owned);
        let stored = Stored {
            session,
            server,
            system,
        };
        serde_json::to_string(&stored).expect("numbers and a text")
    }

    /// `None` for what is none. One from before the system started again has ended, although another process
    /// may have its pid and its start time by now. An older bark did not say which start it was: then it
    /// counts as this one.
    pub fn restored(text: &str) -> Option<Self> {
        let stored: Stored = serde_json::from_str(text).ok()?;
        let is_earlier = match (stored.system.as_deref(), this_start()) {
            (Some(its), Some(this)) => its != this,
            _ => false,
        };
        Some(match is_earlier {
            true => Self::ENDED,
            false => Self {
                session: stored.session,
                server: stored.server,
            },
        })
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(flatten)]
    session: Process,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<Process>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    system: Option<String>,
}

/// Which start of the system this is, if start times count from there. On a Mac they are times of day.
fn this_start() -> Option<&'static str> {
    static THIS: OnceLock<Option<String>> = OnceLock::new();
    let read = || {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        Some(id.trim().to_owned())
    };
    THIS.get_or_init(read).as_deref()
}

/// Whether that process started this one, also through others, and still runs.
pub fn started_by(pid: i32) -> bool {
    let own = i32::try_from(std::process::id());
    own.is_ok_and(|own| Process::above(pid, own).is_some())
}

/// A process that is there, and its parent.
#[cfg(target_os = "linux")]
fn look(pid: i32) -> Option<(Process, i32)> {
    read(
        pid,
        &std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?,
    )
}

/// What `/proc/<pid>/stat` says. `None` if the process has ended.
#[cfg(target_os = "linux")]
fn read(pid: i32, stat: &str) -> Option<(Process, i32)> {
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

/// A process that is there, and its parent.
#[cfg(target_os = "macos")]
fn look(pid: i32) -> Option<(Process, i32)> {
    let (process, parent, is_zombie) = find(pid)?;
    (!is_zombie).then_some((process, parent))
}

/// The same, and whether it has ended without its parent asking how. `None` if nothing is to be read of it.
#[cfg(target_os = "macos")]
fn find(pid: i32) -> Option<(Process, i32, bool)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
    let id = Pid::from_u32(pid.try_into().ok()?);
    let mut system = System::new().ok()?;
    let nothing_more = ProcessRefreshKind::nothing();
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[id]), true, nothing_more);
    let found = system.process(id)?;
    let parent = found.parent().map_or(0, Pid::as_u32);
    // It says 0 when it could read only the name.
    let started = Some(found.start_time()).filter(|started| *started > 0)?;
    let is_zombie = found.status() == ProcessStatus::Zombie;
    Some((Process { pid, started }, parent.try_into().ok()?, is_zombie))
}
