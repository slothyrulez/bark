//! `bark service`: the node as a systemd user service, so that it runs before any session.

use std::error::Error;
use std::fs;
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use bark_node::{Client, Folders};

use crate::setup::Change;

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
    let mut said = match change {
        Change::Show if before.as_deref() == Some(&unit) => {
            format!("bark runs as a service already: {}\n", path.display())
        }
        Change::Show => {
            let other = before.as_deref().and_then(program_of);
            let other = other.map(|it| format!("{} runs {it} now. ", path.display()));
            format!(
                "{}bark would write {}:\n\n{unit}\nand run:\n  systemctl --user daemon-reload\n  \
                systemctl --user enable --now {UNIT}\n\n`bark service --write` does that.\n",
                other.unwrap_or_default(),
                path.display()
            )
        }
        Change::Write => {
            let runs = runs(&folders, Duration::ZERO);
            fs::create_dir_all(path.parent().ok_or("the unit has no folder")?)?;
            let new = path.with_extension("service.new");
            fs::write(&new, &unit)?;
            fs::rename(&new, &path)?;
            systemctl(&["daemon-reload"])?;
            systemctl(&["enable", "--now", UNIT])?;
            if !runs && !self::runs(&folders, Duration::from_secs(5)) {
                return Err(format!(
                    "systemd did not start the node. `journalctl --user -u {UNIT}` says why"
                )
                .into());
            }
            let mut said =
                "The node runs as a service now: systemd starts it again after a crash.\n"
                    .to_owned();
            if runs && !is_active() {
                said.push_str(&format!(
                    "A node runs already, which a session started. The service takes over when it stops. To \
                    stop it now:\n  pkill -u \"$USER\" -fx \"{} node --background\"\n  systemctl --user start {UNIT}\n",
                    program.display()
                ));
            }
            said
        }
        Change::Remove if before.is_none() => return say("bark does not run as a service.\n"),
        Change::Remove => {
            systemctl(&["disable", "--now", UNIT])?;
            fs::remove_file(&path)?;
            systemctl(&["daemon-reload"])?;
            return say(
                "bark no longer runs as a service. Its node stopped, and the next session starts it again.\n",
            );
        }
    };
    if !lingers() {
        said.push_str(
            "Without lingering, systemd starts it when you log in, not when the computer starts. For that \
            too:\n  loginctl enable-linger\n",
        );
    }
    say(&said)
}

/// Whether systemd started a node for these folders. Cheap when there is no unit: each client that finds
/// no node asks this.
pub fn start(folders: &Folders) -> bool {
    let Ok(path) = path() else { return false };
    let Ok(Some(unit)) = read(&path) else {
        return false;
    };
    // A unit for other folders would start another node.
    let ours = environment(folders);
    let is_ours = ours.iter().all(|line| {
        line.as_ref()
            .is_ok_and(|line| unit.lines().any(|it| it == line))
    });
    is_ours
        && output(&["is-enabled", UNIT]).is_ok_and(|said| said.trim() == "enabled")
        && systemctl(&["start", UNIT]).is_ok()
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

fn unit(program: &Path, folders: &Folders) -> Result<String> {
    let program = program.to_str().ok_or("the path of bark is not UTF-8")?;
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
        quoted(program, true)
    ))
}

/// All three folders, so that the node does not depend on what systemd sets.
fn environment(folders: &Folders) -> [Result<String>; 3] {
    let line = |name, path: &Path| -> Result<String> {
        let path = path.to_str().ok_or("a folder of bark is not UTF-8")?;
        Ok(format!("Environment=\"{name}={}\"", escaped(path, false)))
    };
    [
        line("BARK_CONFIG_DIR", &folders.config),
        line("BARK_DATA_DIR", &folders.data),
        line("BARK_RUNTIME_DIR", &folders.runtime),
    ]
}

/// What systemd reads as this word.
fn quoted(word: &str, in_command: bool) -> String {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"/._-+,:@".contains(&byte);
    if word.bytes().all(plain) {
        word.into()
    } else {
        format!("\"{}\"", escaped(word, in_command))
    }
}

fn escaped(text: &str, in_command: bool) -> String {
    let mut out = String::new();
    for character in text.chars() {
        match character {
            '\\' | '"' => out.extend(['\\', character]),
            '%' => out.push_str("%%"),
            '$' if in_command => out.push_str("$$"),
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

fn is_active() -> bool {
    output(&["is-active", UNIT]).is_ok_and(|said| said.trim() == "active")
}

/// Without it, a user's services start at login and end with the last one.
fn lingers() -> bool {
    let user = rustix::process::getuid().as_raw().to_string();
    let said = Command::new("loginctl")
        .args(["show-user", &user, "--property=Linger", "--value"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    said.is_ok_and(|said| String::from_utf8_lossy(&said.stdout).trim() == "yes")
}

fn systemctl(args: &[&str]) -> Result<()> {
    output(args).map(|_| ())
}

fn output(args: &[&str]) -> Result<String> {
    let ran = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .output();
    let ran = match ran {
        Ok(ran) => ran,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            return Err("systemctl is missing: bark service needs systemd".into());
        }
        Err(error) => return Err(error.into()),
    };
    if !ran.status.success() {
        let why = String::from_utf8_lossy(&ran.stderr);
        return Err(format!("systemctl --user {} failed: {}", args.join(" "), why.trim()).into());
    }
    Ok(String::from_utf8_lossy(&ran.stdout).into())
}

fn say(text: &str) -> Result<ExitCode> {
    io::stdout().write_all(text.as_bytes())?;
    Ok(ExitCode::SUCCESS)
}
