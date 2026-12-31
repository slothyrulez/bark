//! Which Claude Code session a client belongs to. The kernel says which process is on the other side
//! of the socket, and its parents lead to the session.

use std::ffi::OsString;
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

    /// This process, and what started it, as long as that runs: when it ends, the system gives this one another parent.
    pub fn this_and_its_starter() -> Option<[Self; 2]> {
        let mut above = Self::upwards(i32::try_from(std::process::id()).ok()?);
        Some([above.next()?, above.next()?])
    }

    /// Claude Code starts the MCP server itself.
    pub fn parent(of: i32) -> Option<Self> {
        let (_, parent) = look(of)?;
        look(parent).map(|(process, _)| process)
    }

    /// That process, its parent, and so on. Each is looked at only when it is asked for.
    pub fn upwards(from: i32) -> impl Iterator<Item = Self> {
        let mut next = Some(from);
        std::iter::from_fn(move || {
            let (process, parent) = look(next.take()?)?;
            next = Some(parent);
            Some(process)
        })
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

    /// Whether the system says that it has ended. Not the contrary of `runs`: when the node cannot look, nobody
    /// knows, and that is `false`. Only for processes of the own user: `/proc` may hide those of others.
    pub fn has_ended(self) -> bool {
        self.pid <= 0 || is_over(self.pid, |now| now != self)
    }

    /// The same for one of which only the pid is known. Of 0 and less nobody knows: the system says 0 for one that it cannot
    /// name here, as from another container.
    pub fn is_gone(pid: i32) -> bool {
        pid > 0 && is_over(pid, |_| false)
    }

    /// Whether the system gives it what others have started and left behind when they ended. What it is the parent of may be
    /// of anybody. So it is no session, also not where an agent program is the first process of a container.
    pub fn adopts(self) -> bool {
        #[cfg(target_os = "linux")]
        let is_of_the_user = is_service_manager(self);
        #[cfg(target_os = "macos")]
        let is_of_the_user = false;
        self.pid == 1 || is_of_the_user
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
    /// The process that lasts as long as the session. The server itself, if what started that has ended.
    pub session: Process,
    /// The MCP server that had the mailbox for it. One session may start several, one after the other or side
    /// by side. `None` if that is not known.
    pub server: Option<Process>,
    /// What started `session`, as that was when it entered for the first time, if it stands for its conversation: the agent
    /// program, or what has ended since. `None` also if it could not be read.
    pub parent: Option<Process>,
}

impl Holder {
    /// Whoever it was, it has ended.
    pub const ENDED: Self = Self {
        session: Process::ENDED,
        server: None,
        parent: None,
    };

    /// Whether `next` can only come after this one, as far as the processes say. For two sessions that have the same
    /// conversation: the node asks for more before a mailbox changes hands. When two agent programs that run have it,
    /// neither comes after the other.
    pub fn is_followed_by(self, next: Self) -> bool {
        let (Some(its), Some(parent)) = (self.parent, next.parent) else {
            return false;
        };
        // One may enter long after it was started, when there is a newer one already. A Mac says only the second, and the
        // system counts its ids upwards.
        let began = |its: Self| (its.session.started, its.session.pid);
        (its == parent && began(self) <= began(next)) || self.session.has_ended() || its.has_ended()
    }

    pub fn stored(self) -> String {
        let Self {
            session,
            server,
            parent,
        } = self;
        let system = this_start().map(str::to_owned);
        let stored = Stored {
            session,
            server,
            parent,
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
                parent: stored.parent,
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
    parent: Option<Process>,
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

/// Whether the system says that no process has this pid, or only one that has ended or `is_another`.
#[cfg(target_os = "linux")]
fn is_over(pid: i32, is_another: impl FnOnce(Process) -> bool) -> bool {
    use rustix::io::Errno;
    match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => read(pid, &stat).is_none_or(|(now, _)| is_another(now)),
        // The second one comes when it ends while somebody reads. Where nobody can look, not even this one is there.
        Err(why) => {
            matches!(Errno::from_io_error(&why), Some(Errno::NOENT | Errno::SRCH))
                && std::fs::exists("/proc/self/stat").unwrap_or(false)
        }
    }
}

/// The same. Not with `kill`: that finds one also after its end, until its parent has asked how it ended.
#[cfg(target_os = "macos")]
fn is_over(pid: i32, is_another: impl FnOnce(Process) -> bool) -> bool {
    use rustix::io::Errno;
    use rustix::process::{Pid, getpgid};
    match find(pid) {
        Some((now, _, is_zombie)) => is_zombie || is_another(now),
        None => Pid::from_raw(pid).is_some_and(|its| getpgid(Some(its)) == Err(Errno::SRCH)),
    }
}

/// The `systemd --user` of somebody.
#[cfg(target_os = "linux")]
fn is_service_manager(it: Process) -> bool {
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", it.pid));
    stat.is_ok_and(|stat| read(it.pid, &stat) == Some((it, 1)) && stat.contains(" (systemd) "))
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
    let (process, parent, is_zombie) = find(pid)?;
    (!is_zombie).then_some((process, parent))
}

/// The same, and whether it has ended without its parent asking how. `None` if nothing is to be read of it.
#[cfg(target_os = "macos")]
fn find(pid: i32) -> Option<(Process, i32, bool)> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System};
    // A user may not read when it was started. It runs for as long as the system does, so its pid is never another one's.
    if pid == 1 {
        return Some((Process { pid, started: 0 }, 0, false));
    }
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
