//! `bark service`: the node as a systemd user service, so that it runs before any session.

use std::error::Error;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::time::{Duration, Instant};

use bark_node::{Client, Folders, Process, on_path, runtime_in, shown};
use rustix::process::{Pid, Signal, kill_process_group};

use crate::Change;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const UNIT: &str = "bark.service";

pub fn service(change: Change) -> Result<ExitCode> {
    if cfg!(target_os = "macos") {
        return Err("on a Mac, bark cannot run as a service yet, so nothing changed".into());
    }
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let program = std::env::current_exe()?;
    let path = path()?;
    let unit = unit(&program, &folders)?;
    let before = read(&path)?;
    // Replaced from a shell with other folders, the service of the user would be lost.
    let others = before.as_deref().filter(|it| !is_for(it, &folders));
    let others = others.map(|it| shown::said(data_of(it).unwrap_or("?"), true));
    let mut said = match (change, others) {
        (Change::Show, _) if before.as_deref() == Some(&unit) => {
            let path = shown::path(&path);
            // The file alone may be left from a `--write` that failed.
            match now(&folders) {
                Now::Runs => format!("bark runs as a service already: {path}\n"),
                Now::Restarts => format!(
                    "{path} is written, and systemd starts its node again after it ended. \
                    `journalctl --user -u {UNIT}` says why it ended, or the end of {}.\n",
                    shown::path(&folders.log())
                ),
                Now::Outside => format!("{path} is written and enabled. {HAND_OVER}"),
                Now::NotEnabled(enabled) => format!(
                    "systemd runs it, but {path} is {enabled}, so it does not start when you log in. \
                    `bark service --write` finishes that.\n"
                ),
                Now::GaveUp => format!(
                    "{path} is written, but its node failed, and systemd does not start it any more. \
                    `journalctl --user -u {UNIT}` says why, or the end of {}. When that is \
                    repaired, `bark restart` starts it again.\n",
                    shown::path(&folders.log())
                ),
                Now::Stopped { enabled, active } => format!(
                    "{path} is written, but systemd does not run it: it is {enabled} and {active}. \
                    `bark service --write` finishes that.\n"
                ),
                Now::Unknown(why) => format!(
                    "{path} is written, but bark could not ask systemd whether it runs it: {why}\n"
                ),
            }
        }
        (Change::Show, others) => {
            let now = match others {
                Some(data) => Some(format!(
                    "{} runs bark for other folders: {data}. ",
                    shown::path(&path)
                )),
                None => before.as_deref().and_then(program_of).map(|it| {
                    format!(
                        "{} runs {} now. ",
                        shown::path(&path),
                        shown::said(&it, true)
                    )
                }),
            };
            let now = match before.is_none().then(|| without_file(&folders)) {
                None | Some(Ok(WithoutFile::Gone)) => now,
                Some(Ok(WithoutFile::Others)) => {
                    return say(&format!("{}\n", may_be_for_others(&path)));
                }
                Some(Ok(WithoutFile::Ours)) => Some(format!(
                    "systemd still runs {UNIT}, but {} is missing. `bark service --remove` ends it. ",
                    shown::path(&path)
                )),
                Some(Err(why)) => Some(format!(
                    "bark could not ask systemd whether it runs {UNIT}: {why}\n"
                )),
            };
            format!(
                "{}bark would write {}:\n\n{unit}\nand run:\n  systemctl --user daemon-reload\n  \
                systemctl --user enable --now {UNIT}\n\n`bark service --write` does that.\n",
                now.unwrap_or_default(),
                shown::path(&path)
            )
        }
        (Change::Write, Some(data)) => {
            return Err(format!(
                "{} runs bark for other folders: {data}, so nothing changed. Take it out first with \
                `bark service --remove`, with the BARK_* settings of that service",
                shown::path(&path)
            )
            .into());
        }
        (Change::Remove, Some(data)) => {
            return Err(format!(
                "{} runs bark for other folders: {data}, so nothing changed. Run this with the BARK_* \
                settings of that service",
                shown::path(&path)
            )
            .into());
        }
        (Change::Write, None) => {
            if before.is_none() && matches!(without_file(&folders)?, WithoutFile::Others) {
                return Err(may_be_for_others(&path).into());
            }
            let runs = runs(&folders, Duration::ZERO);
            // systemd may run it on after somebody deleted its file.
            let was_active = (before.is_some() || runs) && is_active();
            fs::create_dir_all(path.parent().ok_or("the unit has no folder")?)?;
            replace(&path, &unit)?;
            systemctl(&["daemon-reload"])?;
            forgive(&folders);
            systemctl(&["enable", "--now", UNIT])?;
            // Nobody waits when a node ran before.
            let started = if runs {
                Started::Answers
            } else {
                started(&folders)
            };
            let problem = match started {
                Started::Answers => None,
                Started::Not => Some("systemd did not start the node."),
                Started::Silent => {
                    Some("The service was started, but its node does not answer yet.")
                }
            };
            if let Some(problem) = problem {
                return Err(format!(
                    "{problem} `journalctl --user -u {UNIT}` says why, or the end of {}",
                    shown::path(&folders.log())
                )
                .into());
            }
            // The unit may seem active until its node has seen that another one runs, so this does not ask again.
            let mut said = match runs && !was_active {
                true => format!("The service is set up. {HAND_OVER}"),
                false => "The node runs as a service now: systemd starts it again after a crash.\n"
                    .to_owned(),
            };
            if was_active && before.as_deref() != Some(&unit) {
                // `enable --now` leaves a service that runs as it is.
                said.push_str("It still runs as it was set up before. To use the new setup:\n  bark restart\n");
            }
            said
        }
        (Change::Remove, None) => {
            let was_active = match before {
                Some(_) => {
                    let was_active = is_active();
                    systemctl(&["disable", "--now", UNIT])?;
                    fs::remove_file(&path)?;
                    was_active
                }
                None => match without_file(&folders)? {
                    WithoutFile::Gone => return say("bark does not run as a service.\n"),
                    WithoutFile::Others => {
                        return say(&format!("{}\n", may_be_for_others(&path)));
                    }
                    WithoutFile::Ours => {
                        systemctl(&["stop", UNIT])?;
                        // It fails if the service was not enabled, and then there is nothing to do.
                        let _ = systemctl(&["disable", UNIT]);
                        true
                    }
                },
            };
            systemctl(&["daemon-reload"])?;
            return say(if was_active {
                "bark no longer runs as a service. Its node stopped, and the next session starts it again.\n"
            } else {
                "bark no longer runs as a service.\n"
            });
        }
    };
    if !lingers() {
        said.push_str(
            "Without lingering, systemd starts it when you log in and stops it when you log out. To have it \
            run from the start of the computer on:\n  loginctl enable-linger\n",
        );
    }
    say(&said)
}

/// What is true of a unit that is written for these folders.
enum Now {
    /// systemd runs its node, and starts it when the user logs in.
    Runs,
    /// systemd starts its node again, after it ended.
    Restarts,
    /// Its node failed too often. Maybe one that a session started runs instead.
    GaveUp,
    /// A node that a session started runs instead. The service takes over when it stops.
    Outside,
    /// systemd runs its node, but does not start it when the user logs in.
    NotEnabled(String),
    /// Nobody runs it.
    Stopped { enabled: String, active: String },
    /// Why systemd could not be asked.
    Unknown(String),
}

/// Never longer than a few seconds.
fn now(folders: &Folders) -> Now {
    let until = Some(Instant::now() + Duration::from_secs(3));
    let asked =
        state("is-enabled", until).and_then(|enabled| Ok((enabled, state("is-active", until)?)));
    let (enabled, active) = match asked {
        Ok(asked) => asked,
        Err(why) => return Now::Unknown(why.to_string()),
    };
    match (enabled.as_str(), active.as_str()) {
        ("enabled", "active") => Now::Runs,
        // Until RestartSec has passed.
        ("enabled", "activating") => Now::Restarts,
        ("enabled", "failed") => Now::GaveUp,
        ("enabled", _) if runs(folders, Duration::ZERO) => Now::Outside,
        (_, "active") => Now::NotEnabled(enabled),
        _ => Now::Stopped { enabled, active },
    }
}

/// What systemd still runs after somebody deleted the unit's file, which said for which folders it is.
enum WithoutFile {
    Gone,
    /// Its node is the one of these folders.
    Ours,
    /// Or it has no node at the moment.
    Others,
}

fn may_be_for_others(path: &Path) -> String {
    format!(
        "systemd still runs {UNIT}, but {} is missing. It may be for other folders, so nothing changed. \
        To end it:\n  systemctl --user stop {UNIT}",
        shown::path(path)
    )
}

fn without_file(folders: &Folders) -> Result<WithoutFile> {
    let asked = ["show", "--property=ActiveState,MainPID", UNIT];
    let said = output(&asked, Some(Instant::now() + ANSWERS))?;
    let value = |name: &str| {
        let line = said.lines().find_map(|line| line.strip_prefix(name));
        line.ok_or(format!("systemctl --user show {UNIT} did not say {name}"))
    };
    if ["inactive", "failed"].contains(&value("ActiveState=")?) {
        return Ok(WithoutFile::Gone);
    }
    let its = value("MainPID=")?.parse().ok();
    Ok(match node(folders) {
        Some(node) if Some(node.pid) == its => WithoutFile::Ours,
        _ => WithoutFile::Others,
    })
}

/// How a node that a session started gives way to the service.
const HAND_OVER: &str = "A node runs already, which a session started. The service takes over when it \
    stops. To have that now:\n  bark restart\n";

/// For a question to systemd. It may hang.
const ANSWERS: Duration = Duration::from_secs(5);

/// Whether systemd runs the node of these folders. It fails if systemd does not say so.
pub fn has_node(folders: &Folders) -> Result<bool> {
    Ok(is_ours(folders) && asked("is-active")? == "active")
}

/// If systemd should run the node of these folders, but says that it does not: where it says why.
pub fn misses_node(folders: &Folders) -> Option<String> {
    let enabled = is_ours(folders) && asked("is-enabled").ok()? == "enabled";
    let missing = enabled && !has_node(folders).ok()?;
    missing.then(|| {
        format!(
            "The service does not run it. `journalctl --user -u {UNIT}` says why, or the end of {}.\n",
            shown::path(&folders.log())
        )
    })
}

fn asked(question: &str) -> Result<String> {
    state(question, Some(Instant::now() + ANSWERS))
}

/// After too many starts, also by hand, systemd starts a node no more for some minutes, unless this is
/// called.
pub fn forgive(folders: &Folders) {
    if is_ours(folders) {
        let _ = output(&["reset-failed", UNIT], Some(Instant::now() + ANSWERS));
    }
}

/// Ready when the old node has ended and systemd has started another.
pub fn restart(patience: Duration) -> Result<()> {
    output(&["restart", UNIT], Some(Instant::now() + patience)).map(|_| ())
}

/// Whether there is a unit for these folders.
fn is_ours(folders: &Folders) -> bool {
    let unit = path().ok().and_then(|path| read(&path).ok()?);
    unit.is_some_and(|unit| is_for(&unit, folders))
}

/// Whether systemd started a node for these folders, by `until`. Cheap when there is no unit: each client
/// that finds no node asks this.
pub fn start(folders: &Folders, until: Instant) -> bool {
    let Ok(path) = path() else { return false };
    let Ok(Some(unit)) = read(&path) else {
        return false;
    };
    let until = Some(until);
    // A unit for other folders would start another node.
    is_for(&unit, folders)
        && output(&["is-enabled", UNIT], until).is_ok_and(|said| said.trim() == "enabled")
        && output(&["start", UNIT], until).is_ok()
}

fn is_for(unit: &str, folders: &Folders) -> bool {
    environment(folders).iter().all(|line| {
        line.as_ref()
            .is_ok_and(|line| unit.lines().any(|it| it == line))
    })
}

/// As the unit has it.
fn data_of(unit: &str) -> Option<&str> {
    let line = unit
        .lines()
        .find_map(|line| line.strip_prefix("Environment=\"BARK_DATA_DIR="))?;
    line.strip_suffix('"')
}

fn path() -> Result<PathBuf> {
    let absolute = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let config =
        absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|home| home.join(".config")));
    let config = config.ok_or("neither XDG_CONFIG_HOME nor HOME is set")?;
    Ok(config.join("systemd/user").join(UNIT))
}

fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes the unit to a new file and then puts that in its place. What lies at the name of the new one is taken
/// away and never written through: it may be a link, or the rest of a write that stopped.
fn replace(path: &Path, unit: &str) -> Result<()> {
    let new = path.with_extension("service.new");
    let written = || {
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        fs::File::create_new(&new)?.write_all(unit.as_bytes())?;
        fs::rename(&new, path)
    };
    written().map_err(|error| format!("cannot write {}: {error}", shown::path(&new)).into())
}

fn unit(program: &Path, folders: &Folders) -> Result<String> {
    let program = text(program, "the path of bark")?;
    let mut lines = String::new();
    for line in environment(folders) {
        lines.push_str(&line?);
        lines.push('\n');
    }
    Ok(format!(
        "# Written by `bark service --write`. `bark service --remove` takes it out.\n\
        [Unit]\n\
        Description=bark node, which keeps and delivers the messages of agents\n\
        StartLimitIntervalSec=5min\n\
        StartLimitBurst=5\n\
        \n\
        [Service]\n\
        # Not notify: a node that ends at once because another one runs would count as failed.\n\
        Type=exec\n\
        ExecStart={} node --background\n\
        {lines}\
        Restart=on-failure\n\
        RestartSec=2s\n\
        # 3: another node runs already. That is no failure, and trying again would not help.\n\
        SuccessExitStatus=3\n\
        RestartPreventExitStatus=3\n\
        \n\
        [Install]\n\
        WantedBy=default.target\n",
        program_word(program)?
    ))
}

/// All three folders, so that the node does not depend on what systemd sets.
fn environment(folders: &Folders) -> [Result<String>; 3] {
    let line = |name, path: &Path| -> Result<String> {
        let path = text(path, "a folder of bark")?;
        Ok(format!("Environment=\"{name}={}\"", escaped(path)))
    };
    [
        line("BARK_CONFIG_DIR", &folders.config),
        line("BARK_DATA_DIR", &folders.data),
        line("BARK_RUNTIME_DIR", &folders.runtime),
    ]
}

/// A line break would add lines to the unit.
fn text<'a>(path: &'a Path, what: &str) -> Result<&'a str> {
    let text = path.to_str().ok_or(format!("{what} is not UTF-8"))?;
    if text.chars().any(char::is_control) {
        return Err(format!(
            "{what} has a line break or another control character, which a unit cannot hold"
        )
        .into());
    }
    Ok(text)
}

/// What systemd reads as the path of this program. It refuses one with `"` or `\\`, and takes `$` as it
/// is.
fn program_word(program: &str) -> Result<String> {
    if program.contains(['"', '\\']) {
        return Err(format!(
            "systemd cannot start a program whose path has `\"` or `\\`: {program}"
        )
        .into());
    }
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/._-+,:@".contains(&byte);
    let word = program.replace('%', "%%");
    Ok(if program.bytes().all(plain) {
        word
    } else {
        format!("\"{word}\"")
    })
}

/// What systemd reads as this text, between quotes in `Environment=`.
fn escaped(text: &str) -> String {
    let mut out = String::new();
    for character in text.chars() {
        match character {
            '\\' | '"' => out.extend(['\\', character]),
            '%' => out.push_str("%%"),
            _ => out.push(character),
        }
    }
    out
}

/// The program in the `ExecStart` of a unit, if it is not this one's.
fn program_of(unit: &str) -> Option<String> {
    let line = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))?;
    Some(
        line.strip_suffix(" node --background")
            .unwrap_or(line)
            .into(),
    )
}

/// The one that answers for these folders.
#[tokio::main(flavor = "current_thread")]
async fn node(folders: &Folders) -> Option<Process> {
    Client::connect(folders).await.ok()?.node()
}

/// Whether a node can be reached within `patience`.
#[tokio::main(flavor = "current_thread")]
async fn runs(folders: &Folders, patience: Duration) -> bool {
    let until = Instant::now() + patience;
    loop {
        if Client::connect(folders).await.is_ok() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// How long a service that systemd has started may take until its node answers.
const STARTS: Duration = Duration::from_secs(20);

/// Nearly every node answers within this. So systemd is asked only after it, and then each second.
const SOON: Duration = Duration::from_secs(5);

/// What became of the node that systemd was told to start.
enum Started {
    Answers,
    /// systemd says that it is not starting it.
    Not,
    /// The time is over, or systemd says nothing.
    Silent,
}

/// Waits for the node of the service. On a busy computer it takes its time, and one that ended at its
/// first start is started again after a pause: while systemd says that it is on its way, this waits on.
#[tokio::main(flavor = "current_thread")]
async fn started(folders: &Folders) -> Started {
    let began = Instant::now();
    let (until, mut asks_at) = (began + STARTS, began + SOON);
    loop {
        if Client::connect(folders).await.is_ok() {
            return Started::Answers;
        }
        let now = Instant::now();
        if now >= until {
            return Started::Silent;
        }
        if now >= asks_at {
            // With a limit, because systemd may hang.
            match state("is-active", Some(until.min(now + ANSWERS))).as_deref() {
                Ok("active" | "activating") => {}
                Ok(_) => return Started::Not,
                Err(_) => return Started::Silent,
            }
            asks_at = Instant::now() + Duration::from_secs(1);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn is_active() -> bool {
    state("is-active", None).is_ok_and(|it| it == "active")
}

/// Without it, a user's services start at login and end with the last one.
fn lingers() -> bool {
    let user = rustix::process::getuid().as_raw().to_string();
    let Some(mut loginctl) = tool("loginctl") else {
        return false;
    };
    let said = loginctl
        .args(["show-user", &user, "--property=Linger", "--value"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    said.is_ok_and(|said| String::from_utf8_lossy(&said.stdout).trim() == "yes")
}

/// A program of systemd, by its full path. By its name alone, the system would also take one from the folder where
/// somebody stands, if the PATH has a part that is no full path. Without any PATH, from where the system looks then:
/// some start bark so, and their node must still be found to be a service.
fn tool(name: &str) -> Option<Command> {
    let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
    on_path(name, Some(&path)).map(Command::new)
}

fn systemctl(args: &[&str]) -> Result<()> {
    output(args, None).map(|_| ())
}

/// What `systemctl --user is-…` says about the unit. It ends with an error also for a state, such as
/// `disabled`, so only an answer without one is an error.
fn state(question: &str, until: Option<Instant>) -> Result<String> {
    let ran = ran(&[question, UNIT], until)?;
    match String::from_utf8_lossy(&ran.stdout)
        .lines()
        .next()
        .map(str::trim)
    {
        Some(state) if !state.is_empty() => Ok(state.to_owned()),
        _ => Err(failed(&[question, UNIT], &ran).into()),
    }
}

/// systemd repeats what files hold, so its words are led in and moved in.
fn failed(args: &[&str], ran: &Output) -> String {
    let asked = format!("`systemctl --user {}` failed", args.join(" "));
    match shown::moved_in(&String::from_utf8_lossy(&ran.stderr)) {
        said if said.is_empty() => format!("{asked} and gave no reason"),
        said => format!("{asked}. systemctl said:{said}"),
    }
}

fn output(args: &[&str], until: Option<Instant>) -> Result<String> {
    let ran = ran(args, until)?;
    if !ran.status.success() {
        return Err(failed(args, &ran).into());
    }
    Ok(String::from_utf8_lossy(&ran.stdout).into())
}

/// Ended with all it started if it does not end before `until`.
fn ran(args: &[&str], until: Option<Instant>) -> Result<Output> {
    let mut command =
        tool("systemctl").ok_or("systemctl is missing: bark service needs systemd")?;
    // Without it, it cannot reach the user's systemd. Some agents start bark so. XDG ignores a relative one.
    let given = std::env::var_os("XDG_RUNTIME_DIR").filter(|it| Path::new(it).is_absolute());
    if given.is_none()
        && let Some(runtime) = runtime_in(Path::new("/run/user"))
    {
        command.env("XDG_RUNTIME_DIR", runtime);
    }
    let child = command
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn();
    let mut child = child.map_err(|error| format!("systemctl does not start: {error}"))?;
    while let Some(until) = until
        && child.try_wait()?.is_none()
    {
        if Instant::now() >= until {
            let _ = kill_process_group(Pid::from_child(&child), Signal::KILL);
            let _ = child.wait();
            return Err(
                format!("systemctl --user {} did not answer in time", args.join(" ")).into(),
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(child.wait_with_output()?)
}

fn say(text: &str) -> Result<ExitCode> {
    io::stdout().write_all(text.as_bytes())?;
    Ok(ExitCode::SUCCESS)
}
