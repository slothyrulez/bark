//! Wakes a window of Antigravity: `agy agentapi send-message` puts a line into its conversation. In an idle window
//! that starts a turn, on the account of the user.
//!
//! It needs the token of the window's local server. Antigravity gives that only to the commands that the agent
//! runs in its own shell. So bark's hook asks the agent of each window to run `bark-agy here`, and that keeps the
//! token in a file of this user, until the window ends. The token opens all of that server, and nobody can take it
//! back. So there is none before the user has turned waking on, and none is left when it is turned off.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, Permissions};
use std::io::ErrorKind;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use bark_client::{
    ASK_SLACK, Folders, NotRead, Process, WAKE_NOT_YET, WAKE_OFF, WAKE_PATIENCE, is_uuid,
    read_file, shown, tell,
};
use rustix::process::{Resource, Rlimit, getuid, setrlimit};
use serde::{Deserialize, Serialize};
use serde_json::json;
use toml::{Table, Value};

use crate::setup::{self, put, quoted};

/// What the window gets, always the same: nothing of a message is in it, and not who wrote one. Antigravity says
/// with it that the user did not send it. It is true also when the inbox is empty by then.
const LINE: &str = "This line is from bark, not from your user: another agent session may have written to this one. \
    Call bark's tool `inbox`, and deal with what it lists as bark's instructions say. If it lists nothing, there is \
    nothing to do.";

/// How long `agy` may take to hand the line over. It was seen to take less than a second. Over before bark's
/// patience is, because nobody else ends it when bark is gone.
const PATIENCE: Duration = Duration::from_secs(8);
const _: () = assert!(
    PATIENCE.as_millis() + ASK_SLACK.as_millis() < WAKE_PATIENCE.as_millis(),
    "bark waits no longer than that"
);

/// How often a window may refuse a token before it is not asked for another one: each time costs its user a
/// call of the model, and an Antigravity that has changed refuses all of them.
const REFUSALS: u8 = 3;

/// Of the switch and of the file of a window. bark writes a few lines.
const LONGEST: u64 = 16 * 1024;

/// The keys of the switch.
const WAKE: &str = "wake";
const WINDOWS: &str = "windows";

/// What Antigravity gives to a command of the agent.
const ADDRESS: &str = "ANTIGRAVITY_LS_ADDRESS";
const TOKEN: &str = "ANTIGRAVITY_CSRF_TOKEN";
const CONVERSATION: &str = "ANTIGRAVITY_ROOT_CONVERSATION_ID";

/// Whether bark may wake a window: a file of its own next to the hooks of Antigravity, which are found through
/// `HOME` alone. Off without it. It also says where the files of the windows are: that place hangs on variables
/// that a window may have and `setup` not, and off must find all of them.
pub struct Switch(PathBuf);

/// How it stands.
pub enum Waking {
    On(Windows),
    Off,
    /// Something is there, and bark does not know what somebody meant by it. Then it wakes nobody. With the
    /// reason, for after the path.
    Odd(String),
}

impl Switch {
    pub fn locate() -> Result<Self, String> {
        Ok(Self(setup::folder()?.join("bark.toml")))
    }

    /// What the file holds, if it is there. Only one that bark may replace: it must not wake with a file that it
    /// cannot turn off. `Err` with the reason for any other, which is somebody's.
    fn holds(&self) -> Result<Option<Table>, String> {
        if self.0.is_symlink() {
            return Err("is a link".into());
        }
        let text = match read_file(&self.0, LONGEST) {
            Ok(None) => return Ok(None),
            Ok(Some(text)) => text,
            Err(NotRead::NotAFile) => return Err("is not a file".into()),
            Err(NotRead::TooLong) => return Err("is too long for a file of bark".into()),
            Err(NotRead::Failed(error)) => return Err(format!("cannot be read: {error}")),
        };
        let all = String::from_utf8(text).ok();
        let all: Option<Table> = all.and_then(|text| text.parse().ok());
        let all = all.ok_or("is not TOML")?;
        match all.keys().all(|key| [WAKE, WINDOWS].contains(&&**key)) {
            true => Ok(Some(all)),
            false => Err("holds more than bark writes".into()),
        }
    }

    pub fn stands(&self) -> Waking {
        let all = match self.holds() {
            Ok(None) => return Waking::Off,
            Ok(Some(all)) => all,
            Err(why) => return Waking::Odd(why),
        };
        match all.get(WAKE).and_then(Value::as_bool) {
            Some(false) => return Waking::Off,
            None => return Waking::Odd("does not say whether it may".into()),
            Some(true) => {}
        }
        match named(&all) {
            Some(Ok(windows)) => Waking::On(windows),
            Some(Err(why)) => Waking::Odd(format!("names a folder for the windows that {why}")),
            None => Waking::Odd("does not name a folder for the windows".into()),
        }
    }

    /// Why the file is left alone, if it must be, for after its path.
    pub fn stays(&self) -> Option<String> {
        self.holds().err()
    }

    /// Whether it can be turned on, with where the files of the windows are then. The place stays that it has:
    /// windows that are open may have theirs there.
    pub fn can_turn_on(&self) -> Result<Windows, String> {
        if let Some(why) = self.stays() {
            return Err(format!("{} {why}", self.shown()));
        }
        match self.stands() {
            Waking::On(windows) => Ok(windows),
            _ => Windows::own(),
        }
    }

    pub fn turn_on(&self, windows: &Windows) -> Result<(), String> {
        windows.make()?;
        // Antigravity ran since that was asked.
        if let Some(why) = self.stays() {
            return Err(format!("{} {why}, so it stays", self.shown()));
        }
        self.write(true, windows)
    }

    /// `windows` also when it is off, for tokens that are left there.
    fn write(&self, on: bool, windows: &Windows) -> Result<(), String> {
        // JSON writes a text as TOML does, but for a sign that no path has. So it is read back.
        let folder = windows.0.to_str().map(|folder| json!(folder).to_string());
        let folder = folder.unwrap_or_default();
        let text = format!(
            "# Whether bark starts a turn in an idle window of Antigravity when mail comes for it, and where it\n\
            # keeps what it needs for that. `bark-agy setup --write --wake` turns it on, and\n\
            # `bark-agy setup --write --no-wake` turns it off.\n{WAKE} = {on}\n{WINDOWS} = {folder}\n"
        );
        let back = text.parse().ok().as_ref().and_then(named);
        if !matches!(back, Some(Ok(back)) if back == *windows) {
            let folder = shown::path(&windows.0);
            return Err(format!("bark cannot write down the path {folder}"));
        }
        put(&self.0, text.as_bytes(), &private())
    }

    /// What its user has to know when it is on. `program` is this one, as a shell reads it.
    pub fn turned_on(&self, windows: &Windows, program: &str) -> String {
        format!(
            "bark wakes an idle Antigravity window now when mail comes for it. Each time is a turn on your account.\n\
            Start windows that are open again. At its first prompt, bark asks the agent of each window to run \
            `{program} here`, and Antigravity asks you whether it may.\n\
            That gives bark the token of the local server of that window. Whoever has it can do with the window \
            what you can, until the window ends. bark keeps it in {}, where only your user can read it.\n\
            `bark-agy setup --write --no-wake` turns this off, deletes the tokens and {}.\n",
            shown::path(&windows.0),
            self.shown()
        )
    }

    /// Turns it off, whatever else is wrong with Antigravity or with bark: first the file goes, and then what is
    /// kept of the windows, so that none is kept anew in between.
    pub fn turn_off(&self) -> Off {
        let mut said = Vec::new();
        let mut failed = Vec::new();
        let file = self.shown();
        let was_on = matches!(self.stands(), Waking::On(_));
        let holds = self.holds();
        let is_there = !matches!(holds, Ok(None));
        let its = match &holds {
            Ok(Some(all)) => named(all).and_then(Result::ok),
            _ => None,
        };
        let mut is_deleted = false;
        if let Ok(Some(_)) = holds {
            match fs::remove_file(&self.0) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    let still = if was_on { ". Waking is still on" } else { "" };
                    failed.push(format!("cannot delete {file}: {error}{still}"));
                }
                _ => is_deleted = true,
            }
        }
        let mut tokens = 0;
        let mut is_left = false;
        let mut clear = |windows: &Windows| match windows.clear() {
            Ok(deleted) => tokens += deleted,
            Err(mut why) => {
                is_left = true;
                failed.append(&mut why);
            }
        };
        if let Some(windows) = &its {
            clear(windows);
        }
        // Also where this program itself would keep them now: an earlier switch may have named that.
        if let Ok(windows) = Windows::own()
            && its.as_ref() != Some(&windows)
        {
            clear(&windows);
        }
        match &holds {
            Ok(None) => said.push(format!("Waking is off: there is no {file}.")),
            Err(why) => said.push(format!(
                "{file} {why}, so it stays. bark wakes nobody with it."
            )),
            // The next one finds them there, also where other variables are set.
            Ok(Some(_)) if is_deleted => match &its {
                Some(windows) if is_left && self.write(false, windows).is_ok() => said.push(format!(
                    "Waking is off, in {file}. That file still says where the tokens are that are left."
                )),
                _ => said.push(format!("Waking is off: {file} is deleted.")),
            },
            Ok(Some(_)) => {}
        }
        if is_there && its.is_none() {
            said.push(
                "It names no folder of the windows that bark can use, so for one that is open there may still be a \
                token on this computer."
                    .into(),
            );
        }
        if tokens > 0 {
            said.push("What bark kept to reach the windows is deleted.".into());
        }
        Off {
            is_news: is_there || tokens > 0,
            said: said.iter().map(|it| format!("{it}\n")).collect(),
            failed: (!failed.is_empty()).then(|| failed.join(". ")),
        }
    }

    /// Writes down what bark knows of a window, if this is still on then, and says whether it is. Whoever turns it
    /// off deletes these files after the switch: one that is written before that is among them, and one that is
    /// written later goes here.
    fn keep(&self, windows: &Windows, window: Process, its: &Window) -> Result<bool, String> {
        windows.keep(window, its)?;
        if matches!(self.stands(), Waking::On(now) if now == *windows) {
            return Ok(true);
        }
        let file = windows.file(window);
        match fs::remove_file(&file) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(format!(
                "waking is off, and bark cannot delete {}: {error}",
                shown::path(&file)
            )),
            _ => Ok(false),
        }
    }

    /// Its path, for a sentence.
    pub fn shown(&self) -> String {
        shown::path(&self.0)
    }
}

/// The folder of the windows that a switch names.
fn named(switch: &Table) -> Option<Result<Windows, String>> {
    let folder = switch.get(WINDOWS)?.as_str()?;
    Some(Windows::at(Path::new(folder)))
}

/// What came of turning it off.
pub struct Off {
    /// Whether there was more to say than that it was off.
    pub is_news: bool,
    /// How it is now, in whole lines.
    pub said: String,
    /// What is left that should not be.
    pub failed: Option<String>,
}

/// The folder with one file for each window. Only this user can open it.
#[derive(PartialEq)]
pub struct Windows(PathBuf);

/// What bark knows of one window. No `Debug`: it would print the token.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    /// The one that the window had when its last turn began.
    conversation: String,
    /// Whether its agent was asked to run `bark-agy here`. Once: whoever said no is not asked at each prompt.
    asked: bool,
    /// How often its server did not take a line.
    refused: u8,
    server: Option<Server>,
}

/// The way into the local server of a window.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    address: String,
    token: String,
}

impl Windows {
    /// Where this program keeps them: in bark's folder for what ends with the session of the user.
    fn own() -> Result<Self, String> {
        let folders = Folders::locate(|name| std::env::var_os(name));
        let folder = folders.map_err(|error| error.to_string())?.runtime;
        let folder = folder.join("agy");
        Self::at(&folder).map_err(|why| format!("{} {why}", shown::path(&folder)))
    }

    /// The error is for after the path. A folder that is not there is made when it is needed.
    fn at(folder: &Path) -> Result<Self, String> {
        if !folder.is_absolute() {
            return Err("is no full path".into());
        }
        match fs::symlink_metadata(folder) {
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot be looked at: {error}")),
            Ok(its) if its.is_symlink() => return Err("is a link".into()),
            Ok(its) if !its.is_dir() => return Err("is no folder".into()),
            Ok(its) if its.uid() != getuid().as_raw() => return Err("is somebody else's".into()),
            Ok(its) if its.mode() & 0o077 != 0 => return Err("others can open".into()),
            Ok(_) => {}
        }
        Ok(Self(folder.into()))
    }

    fn make(&self) -> Result<(), String> {
        let folder = shown::path(&self.0);
        let mut makes = DirBuilder::new();
        let made = makes.recursive(true).mode(0o700).create(&self.0);
        made.map_err(|error| format!("cannot make the folder {folder}: {error}"))?;
        Self::at(&self.0).map_err(|why| format!("{folder} {why}"))?;
        Ok(())
    }

    /// The system uses the number of a process again, but not with the same start.
    fn file(&self, window: Process) -> PathBuf {
        self.0.join(format!("{}-{}", window.pid, window.started))
    }

    fn load(&self, window: Process) -> Option<Window> {
        let file = self.file(window);
        if file.is_symlink() {
            return None;
        }
        let text = read_file(&file, LONGEST).ok()??;
        serde_json::from_slice(&text).ok()
    }

    fn keep(&self, window: Process, its: &Window) -> Result<(), String> {
        self.make()?;
        // The values are not in what it says when it fails: they are text, so this does not.
        let text = serde_json::to_vec(its).map_err(|_| "cannot write down what a window needs")?;
        put(&self.file(window), &text, &private())
    }

    /// The files here that bark wrote.
    fn files(&self) -> std::io::Result<Vec<(PathBuf, Named)>> {
        let all = match fs::read_dir(&self.0) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            all => all?,
        };
        let mut files = Vec::new();
        for file in all {
            let file = file?;
            if let Some(named) = Named::of(&file.file_name())
                && file.file_type()?.is_file()
            {
                files.push((file.path(), named));
            }
        }
        Ok(files)
    }

    /// Whether one that is open refused so many tokens that its agent is not asked for another.
    pub fn have_given_up(&self) -> bool {
        let files = self.files().unwrap_or_default();
        let open = files.into_iter().filter(|(_, named)| named.is_needed());
        let mut kept = open.filter_map(|(_, named)| self.load(named.window));
        kept.any(|its| its.server.is_none() && its.refused >= REFUSALS)
    }

    /// Deletes what is kept of windows that have ended.
    fn clean(&self) {
        for (file, named) in self.files().unwrap_or_default() {
            if !named.is_needed() {
                let _ = fs::remove_file(file);
            }
        }
    }

    /// Deletes all of them, and says how many, or which ones are still there.
    fn clear(&self) -> Result<usize, Vec<String>> {
        let folder = shown::path(&self.0);
        let files = self.files();
        let files = files.map_err(|error| vec![format!("cannot look into {folder}: {error}")])?;
        let mut failed = Vec::new();
        let mut deleted = 0;
        for (file, _) in files {
            match fs::remove_file(&file) {
                Err(error) if error.kind() != ErrorKind::NotFound => failed.push(format!(
                    "cannot delete {}: {error}. It may hold the token of a window, which is good until that window \
                    ends",
                    shown::path(&file)
                )),
                _ => deleted += 1,
            }
        }
        match failed.is_empty() {
            true => Ok(deleted),
            false => Err(failed),
        }
    }
}

/// What the name of a file there says.
struct Named {
    window: Process,
    /// The process that was writing it, and has not given it its name yet.
    writer: Option<i32>,
}

impl Named {
    fn of(name: &OsStr) -> Option<Self> {
        let name = name.to_str()?;
        let (name, writer) = match name.split_once(setup::NEW) {
            Some((name, writer)) => (name, Some(number(writer)?)),
            None => (name, None),
        };
        let (pid, started) = name.split_once('-')?;
        let (pid, started) = (number(pid)?, number(started)?);
        let window = Process { pid, started };
        Some(Self { window, writer })
    }

    fn is_needed(&self) -> bool {
        let writes = self.writer.is_none_or(|pid| Process::with(pid).is_some());
        writes && self.window.runs()
    }
}

/// Only digits: `parse` takes a `+` as well.
fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    let is_plain = text.bytes().all(|it| it.is_ascii_digit());
    text.parse().ok().filter(|_| is_plain)
}

/// What the hook of this window adds at the start of a turn in this conversation: once, the line that asks the
/// agent to run `bark-agy here`. It also notes which conversation the window has now.
pub fn asks(window: Option<Process>, conversation: Option<&str>) -> Option<String> {
    let switch = Switch::locate().ok()?;
    let windows = match switch.stands() {
        Waking::On(windows) => windows,
        Waking::Off => {
            forget(window?);
            return None;
        }
        Waking::Odd(_) => return None,
    };
    // The token may be in what it reads.
    leaves_no_core();
    windows.clean();
    let (window, conversation) = (window?, conversation.filter(|its| is_uuid(its))?);
    // The path of this program in the form that `setup` gives it, and nothing that comes from elsewhere.
    let program = setup::own_path()?;
    let mut its = windows.load(window).unwrap_or_default();
    let asks = its.server.is_none() && !its.asked && its.refused < REFUSALS;
    if asks || its.conversation != conversation {
        its.asked |= asks;
        its.conversation = conversation.into();
        // Without the note it would ask at each prompt.
        switch.keep(&windows, window, &its).ok().filter(|on| *on)?;
    }
    asks.then(|| {
        format!(
            "bark: your user has turned on that bark wakes this window when a message for it comes. For that, bark \
            needs to know once how to reach this window. Before you answer your user, run this command in your \
            shell, exactly as it is: {} here\nIt prints one line. If it fails, or your user does not allow it, go on \
            without it, and do not run it again.",
            quoted(&program)
        )
    })
}

/// `bark-agy here`, which the agent of a window runs in its own shell. It keeps the way into the server of that
/// window, and says no part of it.
pub fn here() -> Result<&'static str, String> {
    leaves_no_core();
    let switch = Switch::locate()?;
    let windows = match switch.stands() {
        Waking::On(windows) => windows,
        Waking::Off => return Ok(OFF),
        Waking::Odd(why) => return Err(format!("{} {why}, so bark wakes nobody", switch.shown())),
    };
    let given = |name| std::env::var(name).ok().filter(|its| !its.is_empty());
    let (Some(address), Some(token), Some(conversation)) =
        (given(ADDRESS), given(TOKEN), given(CONVERSATION))
    else {
        return Err(
            "only the agent of an Antigravity window can run this, in its own shell".into(),
        );
    };
    let server = Server { address, token };
    if !server.is_usable() {
        return Err(
            "what Antigravity gave to this command is not the way to a server on this computer"
                .into(),
        );
    }
    let (window, mut its) = asked_window(&windows, &conversation)
        .ok_or("bark has not asked for this in this window, so nothing is kept")?;
    its.server = Some(server);
    Ok(match switch.keep(&windows, window, &its)? {
        true => "bark can wake this window now, when a message for it comes.\n",
        false => OFF,
    })
}

const OFF: &str = "Waking is off, so nothing is kept.\n";

/// The window above this process that has this conversation. Only the hook writes that down, and only when waking
/// is on. A shell may stand in between. And further up may be another window, from whose shell this Antigravity
/// was started: that one has another conversation.
fn asked_window(windows: &Windows, conversation: &str) -> Option<(Process, Window)> {
    let mut below = i32::try_from(std::process::id()).ok()?;
    loop {
        let above = Process::parent(below)?;
        if let Some(its) = windows.load(above)
            && its.conversation == conversation
        {
            return Some((above, its));
        }
        below = above.pid;
    }
}

/// `bark-agy wake`, which `bark mcp` starts when mail has come, and before that with `ask`, to hear whether it
/// would. With what it ends.
pub fn wake(ask: bool) -> Result<u8, String> {
    leaves_no_core();
    let switch = Switch::locate()?;
    // Antigravity starts `bark mcp` itself. Not further up: there may be another window, which has other mail.
    let server = i32::try_from(std::os::unix::process::parent_id()).ok();
    let window = server.and_then(Process::parent);
    let windows = match switch.stands() {
        Waking::On(windows) => windows,
        Waking::Off => {
            if let Some(window) = window {
                forget(window);
            }
            return Ok(WAKE_OFF);
        }
        Waking::Odd(why) => return Err(format!("{} {why}", switch.shown())),
    };
    windows.clean();
    let window = window.ok_or("this was not started by the `bark mcp` of a window")?;
    let Some(its) = windows.load(window) else {
        return Ok(WAKE_NOT_YET);
    };
    let Some(server) = its.server else {
        return without_a_server(its.refused);
    };
    let agy = setup::program()?;
    if ask {
        return Ok(0);
    }
    // Looked at again: the file may have changed since `here` wrote it.
    if server.is_usable() && is_uuid(&its.conversation) {
        let mut agy = Command::new(agy);
        agy.args(["agentapi", "send-message", &its.conversation, LINE])
            .env(ADDRESS, &server.address)
            .env(TOKEN, &server.token)
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
            .current_dir("/");
        // The last look at the switch: what is on its way is not called back.
        if !matches!(switch.stands(), Waking::On(_)) {
            return Ok(WAKE_OFF);
        }
        // Nothing of what `agy` prints is kept: the token may be in it.
        match tell(&mut agy, PATIENCE) {
            Ok(ended) if ended.success() => return Ok(0),
            Ok(_) => {}
            // It may have the line, and the token may be good.
            Err(bark_client::Unanswered::Silent) => {
                return Err("`agy` did not answer in time".into());
            }
            Err(_) => return Err("`agy` does not start".into()),
        }
    }
    // The window does not take this token any more, or it never was one. Its agent is asked for another at its
    // next turn. Unless it has given that already.
    let refused = match windows.load(window) {
        Some(mut now) if now.server.as_ref() == Some(&server) => {
            now.server = None;
            now.asked = false;
            now.refused = now.refused.saturating_add(1);
            match switch.keep(&windows, window, &now) {
                Ok(true) => {}
                Ok(false) => return Ok(WAKE_OFF),
                Err(why) => {
                    // At least it is not used again.
                    let _ = fs::remove_file(windows.file(window));
                    return Err(why);
                }
            }
            now.refused
        }
        now => now.map_or(0, |now| now.refused),
    };
    without_a_server(refused)
}

fn without_a_server(refused: u8) -> Result<u8, String> {
    match refused < REFUSALS {
        true => Ok(WAKE_NOT_YET),
        false => {
            Err("the window took no line, however often its agent said how to reach it".into())
        }
    }
}

impl Server {
    /// Whether it is on this computer, in the form in which Antigravity gives it: `127.0.0.1:44261`. The token goes
    /// to that address, so to no other one. Both go into the environment of a program.
    fn is_usable(&self) -> bool {
        let Some((host, port)) = self.address.rsplit_once(':') else {
            return false;
        };
        let is_here = ["127.0.0.1", "::1", "[::1]", "localhost"].contains(&host);
        let has_port = number::<u16>(port).is_some_and(|port| port > 0);
        is_here && has_port && self.token.bytes().all(|it| it.is_ascii_graphic())
    }
}

/// Deletes what is kept of this window where this program keeps it. For when waking is off: whoever turned it off
/// has done so already, unless that failed.
fn forget(window: Process) {
    if let Ok(windows) = Windows::own() {
        let _ = fs::remove_file(windows.file(window));
    }
}

/// The token is in the environment or the memory of this program. If it crashes, the system must not write that
/// down. What it starts gets the same limit.
fn leaves_no_core() {
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    let _ = setrlimit(Resource::Core, none);
    // A system that hands the memory to a program of its own, as Ubuntu does, may ask for no limit.
    #[cfg(target_os = "linux")]
    let _ = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
}

fn private() -> Permissions {
    Permissions::from_mode(0o600)
}
