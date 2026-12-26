//! Puts bark into pi, and takes it out again: one file, which is bark's alone, in the folder from which pi loads
//! such files. And no server `bark` in `mcp.json`: that one would come before the file, and the server would not
//! hear which session it is for. `mcp.json` is pi's and its user's, so pi itself takes that entry out, and whatever
//! is odd in there stops bark.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use bark_client::switch::{Agent, Removed, Switch, Waking};
use bark_client::{
    NOT_INSTALLED, NOTHING_TO_DO, NotRead, STATE_READS, Unanswered, ask, is_version, on_path,
    read_file, same_program, shown, state_fits,
};
use rustix::fs::{Access, access};
use serde_json::{Value, json};

use crate::loads::{Loads, loads};
use crate::script::{self, Script};

/// What an error ends with when it came before the first change.
const NOTHING: &str = ", so nothing changed";
pub const AGAIN: &str = ", and then run this again";
const REMOVE: [&str; 3] = ["mcp", "remove", "bark"];
/// bark's file asks again whether it may wake when a turn ends, or when pi loads it.
const AFTER_ITS_TURN: &str =
    "A window that is open now is woken once its next turn has ended, or after `/reload`.\n";

/// How long `pi` may take to say its version, for `state`, and how much is kept of what it says. It starts Node.js
/// for that, which takes a while on a slow computer, and nothing else there waits. A change of this that takes
/// `state` over its time does not build.
const AGENT: Duration = Duration::from_secs(6);
const _: () = assert!(state_fits(&[AGENT]));
const MOST: usize = 16 * 1024;
/// The longest `mcp.json` that `setup` reads: far more than anybody keeps there.
const LONGEST: u64 = 64 * 1024 * 1024;

/// What `agent: ` says when there is no pi. Then nothing more is said.
const NOT_FOUND: &str = "not found";
/// Not "is not installed": somebody may reach theirs in another way.
const NO_PI: &str = "bark finds no pi: `pi` is not on the PATH.";

/// For the switch, and what it says.
const PI: Agent = Agent {
    name: "pi",
    word: "pi",
};

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    /// And turn waking on, whatever was said before.
    Write {
        wake: bool,
    },
    Remove,
}

/// What it says when it is done and how it ends then, or why it is not done.
pub fn setup(change: Change, bark: Option<&Path>) -> Result<(String, u8), String> {
    let files = Files::locate();
    let named = files.and_then(|files| Ok((files, bark.map(checked).transpose()?)));
    if change == Change::Remove {
        // What is taken out is known without a bark, and without the place of this program.
        return remove(&named?.0);
    }
    let has_pi = found().is_some();
    let planned = named.and_then(|(files, named)| {
        let bark = match named {
            Some(bark) => bark,
            None => beside()?,
        };
        let plan = Plan::of(files, bark).map_err(|why| format!("{why}{NOTHING}"))?;
        Ok(match change {
            Change::Write { wake } => plan.carry_out(wake).map(|said| (said, 0)),
            // Asked to change something, it fails over this as over anything else.
            _ if !plan.is_done() && !has_pi => Ok(not_installed()),
            _ => plan.shown(),
        })
    });
    match planned {
        // Where it cannot tell what is to do and there is no pi, that is the first thing to say.
        Err(_) if change == Change::Show && !has_pi => Ok(not_installed()),
        planned => planned?,
    }
}

/// Turns waking off and does nothing else, so neither pi nor a bark has to be there. Then says how it stands.
pub fn turn_off() -> Result<(String, u8), String> {
    let switch = switch()?;
    let is_ours = switch.turn_off().map_err(|error| error.to_string())?;
    let mut said = waking(&switch, false);
    if !is_ours {
        said += "That file stays as it is.\n";
    }
    Ok((said, 0))
}

/// Whether bark may wake a window of the pi that keeps its settings where this program finds them.
pub fn switch() -> Result<Switch, String> {
    Ok(Switch::of(PI, &folder()?))
}

/// Whether bark wakes a window, and what is missing if it would.
fn waking(switch: &Switch, is_off: bool) -> String {
    let file = switch.shown();
    match switch.stands() {
        Waking::On if is_off => {
            format!(
                "Waking is turned on, in {file}. bark is turned off in pi, so no window is woken.\n"
            )
        }
        Waking::On => format!(
            "bark wakes an idle window of pi when mail comes for it. Each time is a turn on your account. `bark-pi \
            setup --write --no-wake` turns that off, in {file}.\n"
        ),
        Waking::Off => format!(
            "bark does not wake a window of pi: it sees its mail when it calls `inbox`. `bark-pi setup --write \
            --wake` turns that on, in {file}.\n"
        ),
        Waking::Odd(why) => format!("bark does not wake a window of pi: {file} {why}.\n"),
    }
}

fn not_installed() -> (String, u8) {
    (format!("{NO_PI}\n"), NOT_INSTALLED)
}

/// For a bug report: the version of pi after `agent: `, then how bark's file stands there, and what the settings have
/// besides it. Only sentences from here and the number of the version. It never fails, and waits for nothing but the
/// one answer of `pi`.
pub fn state(bark: Option<&Path>) -> String {
    let agent = agent();
    // Every machine gets every extension, so this is the usual case. What a pi left behind says nothing.
    if agent == NOT_FOUND {
        return format!("agent: {agent}\n");
    }
    let Ok(files) = Files::locate() else {
        return format!("agent: {agent}\nSettings: not found\n");
    };
    // Whether the bark that asks is a program at its place is not for a report to judge.
    let bark = match bark {
        Some(bark) => bark.to_str().map(str::to_owned),
        None => beside().ok(),
    };
    // `setup` goes by the text of a path. But a report says how things are, and a link to this bark starts it.
    let starts = |named: &str| match bark.as_deref() {
        Some(asks) if named == asks => "starts this bark",
        Some(asks) if same_program(named, asks) => "starts this bark, by another path",
        _ => "starts another bark than this one",
    };
    let passed = match loads(&files.script, STATE_READS) {
        Loads::Yes => "",
        Loads::Off(_) => ", turned off in the settings",
        Loads::Not(_, how) => how,
    };
    let file = match Lies::at(&files.script) {
        Err(_) => "cannot be read".into(),
        Ok(Lies::Nothing) => format!("missing{passed}"),
        Ok(Lies::Foreign) => "another file has the name".into(),
        Ok(Lies::Own { script, .. }) => {
            let older = if script.is_now {
                ""
            } else {
                ", with an older text"
            };
            format!("{}{older}{passed}", starts(&script.bark))
        }
    };
    let server = match Server::read(&files.servers, STATE_READS) {
        Err(why) if why.too_long => "not looked at, the file is too long".into(),
        Err(_) => "not understood".into(),
        Ok(Server::Missing) => "none".into(),
        Ok(Server::Foreign(_)) => "another server has the name".into(),
        Ok(Server::Bark(entry)) => {
            let off = if entry.off { ", turned off" } else { "" };
            format!("{}{off}", starts(&entry.command))
        }
    };
    let waking = match files.switch.stands() {
        Waking::On => "on",
        Waking::Off => "off",
        Waking::Odd(_) => "not understood",
    };
    format!("agent: {agent}\nFile: {file}\nServer in the settings: {server}\nWaking: {waking}\n")
}

/// The version that `pi --version` prints, `1.11.0` and nothing else, or why there is none. Only a line that is a
/// version as a whole counts: a number somewhere in what pi prints may be anything.
fn agent() -> String {
    let Ok(mut pi) = pi() else {
        return NOT_FOUND.into();
    };
    let said = match ask(pi.arg("--version"), AGENT, MOST) {
        Ok(answer) => answer,
        // It was found, so what is missing is the program that it is written for.
        Err(Unanswered::Missing | Unanswered::Unstarted) => return "does not start".into(),
        Err(Unanswered::Silent) => return "does not answer".into(),
    };
    let version = said.lines().find(|line| is_version(line));
    version.map_or_else(|| "says nothing".into(), str::to_owned)
}

/// Takes out what is bark's, each part on its own: a session without the file has bark by the entry or not at all, so
/// nothing is worse half done. The switch goes first: nobody shall have to mend something else before bark stops
/// waking. What somebody else has under one of the names stays, and is said.
fn remove(files: &Files) -> Result<(String, u8), String> {
    let has_pi = found().is_some();
    // What of bark is out, and what is not or may not be, and why.
    let mut out = Vec::new();
    let mut left = Vec::new();
    // What is to say when all went well.
    let mut said = String::new();
    // Then bark does not know what else it did.
    let mut pi_ran = false;

    // What became of the switch, and what is to say of a no only where there is something else to say.
    let (mut switched, mut no) = (String::new(), String::new());
    match files.switch.remove() {
        Ok(Removed::Nothing) => {}
        Ok(Removed::Said(text)) => switched = text,
        Ok(Removed::No(text)) => no = text,
        Err(error) => left.push(error.to_string()),
    }

    let servers = shown::path(&files.servers);
    match Server::read(&files.servers, LONGEST) {
        Err(why) => left.push(format!(
            "{why}, so bark cannot tell whether its server is in it"
        )),
        Ok(Server::Missing) => {}
        Ok(Server::Foreign(why)) => said += &not_barks(&files.servers, why).stays(),
        Ok(Server::Bark(_)) if !has_pi => left.push(format!(
            "`pi` is not on the PATH, and only pi takes a server out: the one of bark is still in {servers}. Take it \
            out there by hand, or run this again where there is a `pi`"
        )),
        Ok(Server::Bark(entry)) => {
            let (lead, server) = through_pi(&files.servers);
            pi_ran = true;
            match server {
                Ok(Server::Missing | Server::Foreign(_)) => {
                    out.push("The server is out");
                    // Somebody set that, and it is gone with the entry. The keys, never what they hold.
                    if let Some(more) = entry.more() {
                        said += &format!("The server had {more}, which bark does not write.\n");
                    }
                }
                Ok(Server::Bark(_)) => {
                    left.push(format!("{lead}The server of bark is still in {servers}"));
                }
                Err(why) => left.push(format!(
                    "{lead}{why}, so bark cannot tell whether its server is still in it"
                )),
            }
        }
    }

    let file = shown::path(&files.script);
    match Lies::at(&files.script) {
        Err(why) => left.push(format!("{why}, so bark cannot tell whether it is bark's")),
        Ok(Lies::Nothing) => {}
        Ok(Lies::Foreign) => said += &not_written(&files.script).stays(),
        // The link, where it is one, and not what it leads to.
        Ok(Lies::Own { is_link, .. }) => match fs::remove_file(&files.script) {
            Err(error) => left.push(format!("cannot take out {file}: {error}")),
            Ok(()) => {
                out.push("The file is out");
                if is_link {
                    said +=
                        &format!("{file} was a link. The file that it led to is still there.\n");
                }
            }
        },
    }

    if !left.is_empty() {
        let out = match out.as_slice() {
            [] if pi_ran || !switched.is_empty() => String::new(),
            [] => ". Nothing changed".into(),
            out => format!(". {}", out.join(". ")),
        };
        let said = format!("{switched}{said}");
        let said = match said.trim_end() {
            "" => String::new(),
            said => format!(". {}", said.replace('\n', " ")),
        };
        return Err(format!("{}{out}{said}", left.join(". ")));
    }
    if !out.is_empty() {
        let gone = "bark is no longer in pi. A window that is open now keeps it until `/reload`, `/new` or its end.";
        return Ok((format!("{gone}\n{switched}{said}{no}"), 0));
    }
    if has_pi {
        return Ok((format!("bark is not in pi.\n{switched}{said}{no}"), 0));
    }
    let said = format!("{switched}{said}");
    // bark does not show what is said with a 4.
    let code = if said.is_empty() { NOT_INSTALLED } else { 0 };
    let none = format!("{NO_PI} Nothing of bark is in its settings.\n{said}");
    Ok((none, code))
}

/// What matters here of what pi's folder holds.
struct Files {
    servers: PathBuf,
    script: PathBuf,
    /// bark's own, whether it wakes.
    switch: Switch,
    /// pi has made that folder.
    has_folder: bool,
}

impl Files {
    fn locate() -> Result<Self, String> {
        let folder = folder()?;
        Ok(Self {
            servers: folder.join("mcp.json"),
            script: folder.join("extensions/bark.js"),
            switch: Switch::of(PI, &folder),
            has_folder: folder.is_dir(),
        })
    }
}

/// Where pi keeps what its user set, found as pi finds it.
pub fn folder() -> Result<PathBuf, String> {
    let full = |name: &str, path: PathBuf| match path.is_absolute() {
        true => Ok(path),
        false => Err(format!("{name} is not a full path{NOTHING}")),
    };
    let home = || {
        let home = std::env::var_os("HOME").unwrap_or_default();
        full("HOME", home.into())
    };
    let named = std::env::var_os("PI_CODING_AGENT_DIR").filter(|named| !named.is_empty());
    match named.map(PathBuf::from) {
        None => Ok(home()?.join(".pi/agent")),
        Some(named) => match named.strip_prefix("~") {
            Ok(rest) => Ok(home()?.join(rest)),
            Err(_) => full("PI_CODING_AGENT_DIR", named),
        },
    }
}

/// The bark that somebody named. pi starts it from the folder of the session, so only a full path finds it.
fn checked(bark: &Path) -> Result<String, String> {
    let odd = |why: &str| format!("`--bark` {why}{NOTHING}: {}", shown::path(bark));
    if !bark.is_absolute() {
        return Err(odd("is not a full path"));
    }
    let Ok(found) = fs::metadata(bark) else {
        return Err(odd("is not there"));
    };
    if !found.is_file() {
        return Err(odd("is not a file"));
    }
    if bark.file_name().is_none_or(|name| name != "bark") {
        // It would not know its own file again.
        return Err(odd("does not have the name `bark`"));
    }
    if !runs(bark) {
        return Err(odd("cannot be run"));
    }
    let bark = bark.to_str().ok_or_else(|| odd("is not UTF-8"))?;
    Ok(bark.into())
}

/// The bark that lies next to this program, where the installer puts both.
fn beside() -> Result<String, String> {
    let own = std::env::current_exe()
        .map_err(|error| format!("this program does not find itself: {error}{NOTHING}"))?;
    let mut bark = own.with_file_name("bark");
    if !runs(&bark) {
        // On a Mac, a program that was started through a link is named by the link.
        bark = own
            .canonicalize()
            .map_or(bark, |real| real.with_file_name("bark"));
    }
    if !runs(&bark) {
        return Err(format!(
            "there is no bark next to this program: {}. Name yours with `--bark`",
            shown::path(&bark)
        ));
    }
    let bark = bark.into_os_string().into_string();
    bark.map_err(|_| format!("the path of bark is not UTF-8{NOTHING}"))
}

/// The bark to work with.
pub fn named_or_beside(bark: Option<&Path>) -> Result<String, String> {
    bark.map_or_else(beside, checked)
}

/// Whether this is a file that this user can run.
fn runs(program: &Path) -> bool {
    program.is_file() && access(program, Access::EXEC_OK).is_ok()
}

/// Something that stops a change, and that somebody has to see to.
pub struct Blocker {
    pub what: String,
    /// What somebody does about it.
    pub then: String,
}

impl Blocker {
    /// For `--remove`, which takes out only what is bark's.
    fn stays(&self) -> String {
        // It is a path or starts with `the`, and only the second one is a word of a sentence.
        let what = match self.what.strip_prefix("the ") {
            Some(rest) => format!("The {rest}"),
            None => self.what.clone(),
        };
        format!("{what} and stays: take it out by hand if it shall go.\n")
    }

    fn refusal(&self) -> String {
        format!("{}{NOTHING}: {}", self.what, self.then)
    }
}

/// About a server `bark` that starts no bark.
fn not_barks(servers: &Path, why: &str) -> Blocker {
    Blocker {
        what: format!(
            "the server `bark` in {} is not bark's ({why})",
            shown::path(servers)
        ),
        then: format!("give it another name there or take it out by hand{AGAIN}"),
    }
}

/// About something else in the place of bark's file.
fn not_written(script: &Path) -> Blocker {
    Blocker {
        what: format!("{} is not as bark writes it", shown::path(script)),
        // Not another name: pi would load it under that too, and two files cannot give it one server.
        then: format!("move it out of that folder{AGAIN}"),
    }
}

/// What is to do, from one look at both files. Without an option it is shown, and `--write` carries it out, so
/// the two cannot say different things.
struct Plan {
    files: Files,
    bark: String,
    script: ScriptStep,
    server: ServerStep,
    loads: Loads,
}

enum ScriptStep {
    Keep,
    Add,
    /// With what is there now, and what was there.
    Replace(&'static str, &'static str),
    Blocked(Blocker),
}

enum ServerStep {
    None,
    /// It is a bark's, and the file stands for all of it. With what is to say of one that is not this bark's: what
    /// it does now, and what it did.
    Goes(Option<(&'static str, &'static str)>),
    /// Somebody turned bark off there. That also holds for the file, which comes after it.
    Off,
    Blocked(Blocker),
}

impl Plan {
    /// The error is what it could not read.
    fn of(files: Files, bark: String) -> Result<Self, Unread> {
        let server = match Server::read(&files.servers, LONGEST)? {
            Server::Missing => ServerStep::None,
            Server::Foreign(why) => ServerStep::Blocked(not_barks(&files.servers, why)),
            // Whichever bark it starts: the file comes after it all the same.
            Server::Bark(entry) if entry.off => ServerStep::Off,
            Server::Bark(entry) => match entry.more() {
                Some(more) => ServerStep::Blocked(Blocker {
                    what: format!(
                        "the server `bark` in {} has {more}, which bark's file would not keep",
                        shown::path(&files.servers)
                    ),
                    then: format!("`bark setup pi --remove` takes it out{AGAIN}"),
                }),
                None if entry.command == bark => ServerStep::Goes(None),
                None if Path::new(&entry.command).is_absolute() => {
                    ServerStep::Goes(Some(("starts another bark", "started another bark")))
                }
                None => ServerStep::Goes(Some((
                    "starts a bark without a full path",
                    "started a bark without a full path",
                ))),
            },
        };
        let script = match Lies::at(&files.script)? {
            Lies::Nothing => ScriptStep::Add,
            Lies::Foreign => ScriptStep::Blocked(not_written(&files.script)),
            Lies::Own { script, .. } if script.is_now && script.bark == bark => ScriptStep::Keep,
            // What it leads to may be in a repository of its user, and a file in the place of the link would come
            // apart from it.
            Lies::Own { is_link: true, .. } => ScriptStep::Blocked(Blocker {
                what: format!("{} is a link", shown::path(&files.script)),
                then: format!("take it away{AGAIN}"),
            }),
            Lies::Own { script, .. } if script.bark == bark => {
                ScriptStep::Replace("has an older text", "had an older text")
            }
            Lies::Own { .. } => ScriptStep::Replace("starts another bark", "started another bark"),
        };
        let loads = loads(&files.script, LONGEST);
        Ok(Self {
            files,
            bark,
            script,
            server,
            loads,
        })
    }

    /// Nothing is to do, also because its user turned it off.
    fn is_done(&self) -> bool {
        self.is_off() || (self.is_in() && !self.files.switch.is_unsaid())
    }

    /// Its user turned bark off in pi. Then nothing is woken either, and they may want nothing of bark now.
    fn is_off(&self) -> bool {
        matches!(self.server, ServerStep::Off) || matches!(self.loads, Loads::Off(_))
    }

    /// Each session gets bark's server from the file.
    fn is_in(&self) -> bool {
        matches!(
            (&self.server, &self.loads, &self.script),
            (ServerStep::None, Loads::Yes, ScriptStep::Keep)
        )
    }

    /// Whether anything is in the way, as far as that is seen without writing: of more than one thing the first. It is asked
    /// before the first change, and when the plan is only shown.
    fn can_be_done(&self) -> Result<(), String> {
        let blockers = [
            match &self.server {
                ServerStep::Blocked(blocker) => Some(blocker),
                _ => None,
            },
            match &self.script {
                ScriptStep::Blocked(blocker) => Some(blocker),
                _ => None,
            },
            // An entry that works must not go for a file that pi passes over.
            match &self.loads {
                Loads::Not(blocker, _) => Some(blocker),
                _ => None,
            },
        ];
        if let Some(blocker) = blockers.into_iter().flatten().next() {
            return Err(blocker.refusal());
        }
        if matches!(self.script, ScriptStep::Add | ScriptStep::Replace(..)) {
            can_write_beside(&self.files.script).map_err(|blocker| blocker.refusal())?;
        }
        // pi writes that one in its place.
        if matches!(self.server, ServerStep::Goes(_))
            && access(&self.files.servers, Access::WRITE_OK).is_err()
        {
            let blocker = Blocker {
                what: format!("cannot write {}", shown::path(&self.files.servers)),
                then: format!("give yourself the right to write it{AGAIN}"),
            };
            return Err(blocker.refusal());
        }
        Ok(())
    }

    /// When nothing is to do.
    fn already(&self) -> String {
        let is_in = self.stands_already();
        format!("{is_in}{}", waking(&self.files.switch, self.is_off()))
    }

    fn stands_already(&self) -> String {
        match (&self.server, &self.loads) {
            (ServerStep::Off, _) => format!(
                "bark is turned off in pi: `enabled` is false for the server `bark` in {}. `bark setup pi --remove` \
                takes that server out.\n",
                shown::path(&self.files.servers)
            ),
            (_, Loads::Off(settings)) => format!(
                "bark's file is turned off in pi: `extensions` in {} leaves {} out. To turn it on, take that entry out there.\n",
                shown::path(settings),
                shown::path(&self.files.script)
            ),
            _ => "bark is already in pi.\n".into(),
        }
    }

    /// What `--write` would do, and how `setup` ends with that. What `--write` would refuse is refused here too:
    /// nobody shall say yes to a plan that then fails.
    fn shown(&self) -> Result<(String, u8), String> {
        if self.is_done() {
            return Ok((self.already(), NOTHING_TO_DO));
        }
        self.can_be_done()?;
        if self.is_in() {
            let plan = "bark is in pi, and nobody has said yet whether it may wake a window. Nothing has changed yet.";
            return Ok((format!("{plan}\n\n{}", self.will_wake()), 0));
        }
        let file = shown::path(&self.files.script);
        let (needs, mut plan) = match self.script {
            ScriptStep::Keep => ("a change", format!("The file is there already, {file}.\n")),
            _ => (
                "a file",
                format!(
                    "The file, {file}:\n\n{}\npi loads it by itself, and it gives each session bark's server.\n",
                    script::render(&self.bark)
                ),
            ),
        };
        if let ScriptStep::Replace(now, _) = self.script {
            plan += &format!(
                "It would take the place of the file of bark that is there now, which {now}.\n"
            );
        }
        if let ServerStep::Goes(other) = self.server {
            let starts = other.map(|(now, _)| format!(" {now}, and"));
            plan += &format!(
                "\nThe server `bark` in {}{} would go: with it, bark does not hear which session it is for. pi takes it \
                out:\n\npi {}\n\nA project whose `.pi/mcp.json` turns `bark` off with `enabled` alone needs that server: \
                without it, bark runs there too.\n",
                shown::path(&self.files.servers),
                starts.unwrap_or_default(),
                shown::command(&REMOVE)
            );
        }
        let plan = format!(
            "bark needs {needs} in pi. Nothing has changed yet.\n\n{plan}\n{}",
            self.will_wake()
        );
        Ok((plan, 0))
    }

    /// What a yes to the plan costs, and how to have it off. Where pi has no folder yet there is no place for a no.
    fn will_wake(&self) -> String {
        let switch = &self.files.switch;
        if !switch.is_unsaid() && switch.stands() != Waking::On {
            return waking(switch, false);
        }
        let when = match self.files.has_folder {
            true => "now or later",
            false => "once bark is in pi",
        };
        format!(
            "bark will then wake an idle window of pi when mail comes for it. Each time is a turn on your account. \
            `bark-pi setup --write --no-wake` turns that off, {when}, in {}.\n",
            switch.shown()
        )
    }

    /// The file first. Until pi has taken the entry out, a session that starts has bark by the entry, and after that
    /// by the file: there is no moment in which it has none. Waking comes last, when bark is in. It is turned on where
    /// nobody has said yes or no, or with `wake`.
    fn carry_out(&self, wake: bool) -> Result<String, String> {
        let switch = &self.files.switch;
        if wake && let Some(why) = switch.stays() {
            return Err(format!("{} {why}{NOTHING}", switch.shown()));
        }
        let turn = || match wake {
            true => switch.turn(true),
            false => switch.turn_on_if_unsaid(),
        };
        if self.is_done() {
            if wake {
                turn().map_err(|error| error.to_string())?;
            }
            let again = match wake && !self.is_off() {
                true => AFTER_ITS_TURN,
                false => "",
            };
            return Ok(format!("{}{again}", self.already()));
        }
        if found().is_none() {
            return Err(format!(
                "`pi` is not on the PATH{NOTHING}. Is pi installed?"
            ));
        }
        self.can_be_done()?;
        let mut gone = String::new();
        let mut said = match self.is_in() {
            true => "bark is already in pi.\n",
            false => "bark is in pi now. A window that is open now gets it with `/reload`.\n",
        }
        .to_owned();
        if !matches!(self.script, ScriptStep::Keep) {
            put(&self.files.script, &script::render(&self.bark))
                .map_err(|why| format!("{why}{NOTHING}"))?;
        }
        if let ScriptStep::Replace(_, was) = self.script {
            said += &format!("It took the place of a file of bark that {was}.\n");
        }
        if let ServerStep::Goes(other) = self.server {
            let servers = shown::path(&self.files.servers);
            let (lead, server) = through_pi(&self.files.servers);
            match server {
                Ok(Server::Missing) => {
                    gone = format!(", and the server `bark` is gone from {servers}");
                    let started = other.map(|(_, was)| format!(", which {was},"));
                    said += &format!(
                        "The server `bark`{} is gone from {servers}: the file does its work.\n",
                        started.unwrap_or_default()
                    );
                }
                Ok(_) => {
                    return Err(format!(
                        "{lead}The file is in, and the server `bark` is still in {servers}. It comes before the \
                        file, so bark does not hear which session it is for: take the server out by hand, or run \
                        `bark setup pi --write` again"
                    ));
                }
                Err(why) => {
                    return Err(format!(
                        "{lead}The file is in. {why}, so bark cannot tell whether the server `bark` is still in it"
                    ));
                }
            }
        }
        // pi had the time to do something else, and so had everybody.
        if let Some(why) = self.is_not_in() {
            return Err(format!(
                "{why}{gone}. So bark is not in pi: run `bark setup pi --write` again"
            ));
        }
        turn().map_err(|error| format!("bark is in pi, but wakes no window: {error}"))?;
        said += &waking(switch, false);
        if self.is_in() && switch.stands() == Waking::On {
            said += AFTER_ITS_TURN;
        }
        Ok(said)
    }

    /// Why bark's file, which was seen or written, does not do its work now.
    fn is_not_in(&self) -> Option<String> {
        let file = shown::path(&self.files.script);
        match Lies::at(&self.files.script) {
            Err(why) => return Some(why.to_string()),
            Ok(Lies::Nothing) => return Some(format!("{file} is not there any more")),
            Ok(Lies::Own { script, .. }) if script.is_now && script.bark == self.bark => {}
            Ok(_) => return Some(format!("{file} is not as bark wrote it any more")),
        }
        match loads(&self.files.script, LONGEST) {
            Loads::Yes => None,
            _ => Some(format!("{file} is in, but pi does not load it")),
        }
    }
}

/// What lies in the place of bark's file.
enum Lies {
    Nothing,
    Own {
        script: Script,
        /// It is behind a link.
        is_link: bool,
    },
    /// Not what bark writes, or no file at all.
    Foreign,
}

impl Lies {
    fn at(file: &Path) -> Result<Self, Unread> {
        let is_link = file.is_symlink();
        let text = match read_file(file, script::LONGEST) {
            Ok(None) => return Ok(Self::Nothing),
            Ok(Some(text)) => text,
            Err(NotRead::NotAFile | NotRead::TooLong) => return Ok(Self::Foreign),
            // Of a file that is not there it says so in another way. So this is a link to nothing.
            Err(NotRead::Failed(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::Foreign);
            }
            Err(NotRead::Failed(error)) => {
                return Err(format!("{} cannot be read: {error}", shown::path(file)).into());
            }
        };
        Ok(script::parse(&text).map_or(Self::Foreign, |script| Self::Own { script, is_link }))
    }
}

/// The entry named `bark` among the servers of pi.
enum Server {
    Missing,
    /// It starts a bark: a program of that name with `mcp` for its only argument.
    Bark(Entry),
    /// It starts no bark, and why not.
    Foreign(&'static str),
}

struct Entry {
    /// What it starts. For looking at the file, never for saying.
    command: String,
    off: bool,
    /// Its keys that bark's file does not stand for, as they may be said.
    more: Vec<String>,
}

impl Server {
    /// The error is what is the matter with the file.
    fn read(file: &Path, most: u64) -> Result<Self, Unread> {
        let named = shown::path(file);
        let text = match read_file(file, most) {
            Ok(None) => return Ok(Self::Missing),
            Ok(Some(text)) => text,
            Err(NotRead::TooLong) => {
                return Err(Unread {
                    why: format!("{named} is too long for a file of pi"),
                    too_long: true,
                });
            }
            Err(NotRead::NotAFile) => return Err(format!("{named} is not a file").into()),
            Err(NotRead::Failed(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Err(format!("{named} is a link to nothing").into());
            }
            Err(NotRead::Failed(error)) => {
                return Err(format!("{named} cannot be read: {error}").into());
            }
        };
        // pi takes this mark at the start away.
        let text = text.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&text);
        // Only the place: what serde says about a wrong value repeats that value.
        let all = serde_json::from_slice::<serde_json::Map<String, Value>>(text);
        let all = all.map_err(|error| {
            let line = error.line();
            format!("{named} is not the JSON that pi keeps there, at line {line}")
        })?;
        let servers = match all.get("mcpServers") {
            None => return Ok(Self::Missing),
            Some(Value::Object(servers)) => servers,
            Some(_) => {
                return Err(format!("{named} has an `mcpServers` that is not an object").into());
            }
        };
        Ok(match servers.get("bark") {
            None => Self::Missing,
            Some(entry) => Entry::parse(entry).map_or_else(Self::Foreign, Self::Bark),
        })
    }
}

impl Entry {
    fn parse(entry: &Value) -> Result<Self, &'static str> {
        let entry = entry.as_object().ok_or("it is not an object")?;
        let command = entry.get("command").and_then(Value::as_str);
        let command = command.ok_or("it has no `command`")?;
        if Path::new(command)
            .file_name()
            .is_none_or(|name| name != "bark")
        {
            return Err("its `command` is another program");
        }
        if entry.get("args") != Some(&json!(["mcp"])) {
            return Err("its `args` are not `mcp` alone");
        }
        let mut more = Vec::new();
        for (key, value) in entry {
            let is_kept = match key.as_str() {
                "command" | "args" => true,
                // What pi takes it for without the key, and what bark's file asks for itself.
                "type" => value == "stdio",
                "enabled" => value.is_boolean(),
                "exposure" => value == "direct",
                _ => false,
            };
            let named = named(key);
            if !is_kept && !more.contains(&named) {
                more.push(named);
            }
        }
        Ok(Self {
            command: command.into(),
            off: entry.get("enabled") == Some(&Value::Bool(false)),
            more,
        })
    }

    /// What it has that would be lost with it. No more than somebody reads.
    fn more(&self) -> Option<String> {
        let (named, rest) = self.more.split_at(self.more.len().min(5));
        let rest = match rest.len() {
            0 => String::new(),
            rest => format!(" and {rest} more"),
        };
        (!named.is_empty()).then(|| format!("{}{rest}", named.join(", ")))
    }
}

/// A key of bark's own entry, as it may be said. Somebody else wrote it, so only a plain word is repeated.
fn named(key: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !key.is_empty() && key.len() <= 40 && key.chars().all(plain) {
        format!("`{key}`")
    } else {
        "a key that is no plain word".into()
    }
}

/// What is the matter with a file of pi.
struct Unread {
    why: String,
    /// Then nobody looked at what is in it.
    too_long: bool,
}

impl From<String> for Unread {
    fn from(why: String) -> Self {
        let too_long = false;
        Self { why, too_long }
    }
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

/// Whether this user can put a file into the folder of this one: it is written under another name first, beside the
/// old one. Where there is no folder yet, the question is about the one that it is made in. A link to nothing is
/// there: no folder can be made in its place.
fn can_write_beside(file: &Path) -> Result<(), Blocker> {
    let mut folders = file.ancestors().skip(1);
    let Some(folder) = folders.find(|folder| folder.exists() || folder.is_symlink()) else {
        return Ok(());
    };
    let named = shown::path(folder);
    let (what, first) = if !folder.exists() {
        (
            format!("the folder {named} is a link to nothing"),
            "make the folder that it leads to, or take the link away",
        )
    } else if !folder.is_dir() {
        (format!("{named} is not a folder"), "take it away")
    } else if access(folder, Access::WRITE_OK | Access::EXEC_OK).is_err() {
        (
            format!("cannot write into the folder {named}"),
            "give yourself the right to write there",
        )
    } else {
        return Ok(());
    };
    let then = format!("{first}{AGAIN}");
    Err(Blocker { what, then })
}

/// Puts the file there whole or not at all: pi may load it at any time. So all of it is written under another name
/// first, which only this run has, and which pi does not take for one of its files. pi runs what is in it, so nobody
/// else may write it, whatever was allowed before.
fn put(file: &Path, text: &str) -> Result<(), String> {
    let cannot =
        |path: &Path, error: io::Error| format!("cannot write {}: {error}", shown::path(path));
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder).map_err(|error| cannot(folder, error))?;
    }
    let mut new = file.as_os_str().to_owned();
    new.push(format!(".new.{}", std::process::id()));
    let new = PathBuf::from(new);
    // One of an earlier run that had this number and did not get to its end.
    let _ = fs::remove_file(&new);
    let write = || {
        let mut options = File::options();
        let mut written = options
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&new)?;
        written.write_all(text.as_bytes())?;
        written.sync_all()
    };
    let put = write().map_err(|error| cannot(&new, error));
    let put = put.and_then(|()| fs::rename(&new, file).map_err(|error| cannot(file, error)));
    if put.is_err() {
        let _ = fs::remove_file(&new);
    }
    put
}

/// Has `pi` take the server `bark` out, which was seen to be bark's. How that ended, up to where a sentence may
/// follow, and what the file says now, whatever pi says: it may do its work and then fail over something else, or
/// say nothing and not have done it.
fn through_pi(servers: &Path) -> (String, Result<Server, Unread>) {
    let asked = format!("`pi {}`", shown::command(&REMOVE));
    let ran = pi().map(|mut pi| pi.args(REMOVE).stdin(Stdio::null()).output());
    let lead = match ran {
        Err(why) => format!("{why}. "),
        Ok(Err(error)) => format!("`pi` does not start: {error}. "),
        Ok(Ok(ran)) if ran.status.success() => format!("{asked} reported no error. "),
        // pi may repeat what its files say, so it is led in and moved in.
        Ok(Ok(ran)) => match shown::moved_in(&String::from_utf8_lossy(&ran.stderr)) {
            said if said.is_empty() => format!("{asked} failed and said nothing. "),
            said => format!("{asked} failed. pi said:{said}\n"),
        },
    };
    (lead, Server::read(servers, LONGEST))
}

/// The `pi` that is started, with its full path.
fn found() -> Option<PathBuf> {
    on_path("pi", std::env::var_os("PATH").as_deref())
}

/// `pi` as this program starts it: from a folder that is no project.
fn pi() -> Result<Command, String> {
    let mut pi = Command::new(found().ok_or("`pi` is not on the PATH")?);
    pi.current_dir("/");
    Ok(pi)
}
