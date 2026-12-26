//! Puts bark into Codex, and takes it out again: one server, which `codex mcp` keeps. The file belongs to
//! Codex, so this only reads it, and whatever is odd stops it.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use bark_client::shown::{self, path, said, visible};
use bark_client::{
    Answer, NOT_INSTALLED, NOTHING_TO_DO, NotRead, Unanswered, ask, is_version, on_path, read_file,
    same_program, state_fits,
};
use serde_json::{Map, Value};

use crate::Result;
use crate::wake::{Switch, Waking};

/// Not `mcp list`: that one asks every server of the user that is reached over the network, and waits for it.
const GET: [&str; 4] = ["mcp", "get", "bark", "--json"];
/// The last line that `codex mcp get` writes when there is no such server, as Codex 0.180.0 does. A warning may
/// come before it. Nothing else counts as "no bark": after a wrong one, `add` would replace an entry.
const NO_SERVER: &str = "Error: No MCP server named 'bark' found.";
const REMOVE: [&str; 3] = ["mcp", "remove", "bark"];

/// Codex gives a server only a few variables, and not this one. So an entry names the place of a Codex
/// that is kept somewhere else, and bark can reach that Codex.
const PLACE: &str = "CODEX_HOME";

/// Of the servers only: `--remove` has dealt with the switch before.
const UNCHANGED: &str = "so nothing changed in Codex's servers";
const OTHER: &str = "Codex has another server with the name bark, and that one stays as it is";

/// For `state`: how long Codex may need for each of its two answers, and how much of one is read. A change
/// that takes `state` over its time does not build.
const AGENT: Duration = Duration::from_secs(3);
const _: () = assert!(state_fits(&[AGENT, AGENT]));
const MOST: usize = 16 * 1024;
/// No file of Codex is as long as this.
const LONGEST: u64 = 64 * 1024 * 1024;

/// What setup says of a Codex that it does not find.
pub const ABSENT: &str = "`codex` is not on the PATH";

/// The entry named `bark` among the servers of Codex.
#[derive(PartialEq)]
enum Server {
    Missing,
    /// It starts another bark, or names another place of Codex. `add` would replace it without a word.
    Old {
        command: String,
    },
    Current {
        enabled: bool,
    },
    /// Not bark's: another program, or bark with other arguments.
    Other,
}

/// What the user's own file has under the name `bark`.
#[derive(PartialEq)]
enum Holds {
    Nothing,
    /// The same entry that `codex mcp get` shows as bark's, of whichever bark.
    Barks,
    Other,
}

/// What setup says, and the number that it ends with. The number tells bark which of the answers that are no fault
/// it is.
pub struct Said {
    pub text: String,
    pub code: u8,
    /// Why the switch did not change, when the server is there.
    pub failed: Option<Box<dyn std::error::Error>>,
}

/// How bark's server stands in Codex, without which no session is woken.
#[derive(Clone, Copy, PartialEq)]
enum Serves {
    /// It was there.
    Already,
    /// Setup has just added it.
    New,
    /// It is there, but turned off in Codex.
    Off,
    /// `--write` would add it.
    Planned,
}

impl Said {
    fn done(text: impl Into<String>) -> Self {
        Self::with(text, 0)
    }

    fn with(text: impl Into<String>, code: u8) -> Self {
        Self {
            text: text.into(),
            code,
            failed: None,
        }
    }
}

/// Takes the server of bark out of Codex, and says what came of it. With a bark only if somebody named one: the
/// entry goes whichever bark it starts.
pub fn remove(program: Option<&Path>, place: Option<&str>) -> Result<Said> {
    if let Some(program) = program {
        // bark always names itself, so the way without a bark is said as it can be typed.
        let why = |error| {
            format!("{error}. `bark-codex setup --remove` takes bark out, whichever one it starts")
        };
        checked(program).map_err(why)?;
    }
    let settings = settings(place)?;
    let file = path(&settings);
    let held = || {
        holds(&settings).map_err(|why| {
            format!("{file} {why}, so bark cannot tell whether its server is in Codex")
        })
    };
    // It names what stays. Nobody hears of it otherwise, and whoever deletes bark wants to be done with it.
    let other = format!(
        "The server `bark` in {file} is not bark's and stays: take it out by hand if it shall go.\n"
    );
    let Some(agent) = self::program() else {
        // Only Codex takes its server out. Without it, whoever wants to be rid of bark must hear what is left, and
        // where: the user's own file says it.
        let none = format!("bark is not in Codex: {file} has nothing of bark, and {ABSENT}.\n");
        return match held().map_err(|why| format!("{why}: {ABSENT}"))? {
            Holds::Barks => Err(format!(
                "bark's server is still in {file}: bark finds no Codex to take it out, {ABSENT}"
            )
            .into()),
            // bark does not show what is said with this number.
            Holds::Nothing => Ok(Said::with(none, NOT_INSTALLED)),
            Holds::Other => Ok(Said::done(none + &other)),
        };
    };
    // Codex answers with somebody else's. The user's own file may have it, or not: then another file does.
    let named = |held: &Holds| match held {
        Holds::Other => other.clone(),
        _ => format!(
            "The server `bark` that Codex has from another file than {file} is not bark's and stays.\n"
        ),
    };
    let found = || server(&agent, None, place);
    let before = found()?;
    if before == Server::Missing {
        return Ok(Said::done("bark is not in Codex.\n"));
    }
    // Codex takes out of the user's file whatever has the name there. So it is asked only where that is bark's own,
    // also when another file lies over it.
    let held = held()?;
    if held != Holds::Barks {
        if before == Server::Other {
            let named = named(&held);
            return Ok(Said::done(format!("bark is not in Codex.\n{named}")));
        }
        let still = format!(
            "bark is still in Codex: its server is from another file than {file}, which setup does not change, \
            {UNCHANGED}"
        );
        return Err(match held {
            Holds::Other => format!("{still}\n{}", other.trim_end()),
            _ => still,
        }
        .into());
    }
    codex(&agent, &REMOVE)?;
    let stays = match (found()?, holds(&settings)) {
        (Server::Missing, _) => String::new(),
        (Server::Other, Ok(held)) if held != Holds::Barks => named(&held),
        // Another file is named for it only when the user's is seen to have none.
        (Server::Old { .. } | Server::Current { .. }, Ok(Holds::Nothing)) => {
            return Err(format!(
                "{file} has none now, but Codex still has a server `bark`: from another file, which setup \
                does not change"
            )
            .into());
        }
        _ => return Err(still("in", &REMOVE)),
    };
    Ok(Said::done(format!(
        "bark is no longer in Codex. Sessions that are open now keep it until they end.\n{stays}"
    )))
}

/// Turns waking off and does nothing else, so neither Codex nor a bark has to be there. Then says how it stands.
pub fn turn_off() -> Result<Said> {
    let switch = Switch::at(place()?.as_deref())?;
    let is_ours = switch.turn_off()?;
    let mut said = Said::done(waking(&switch.stands(), Serves::Already, &switch.shown()));
    if !is_ours {
        said.text.push_str("That file stays as it is.\n");
    }
    Ok(said)
}

/// Shows what bark needs in Codex, or adds it, and says what came of it. Then whether bark wakes a session. It turns
/// that on where nobody has said yes or no, or with `wake`: only when the server is there, which does it.
pub fn setup(write: bool, program: &Path, wake: bool) -> Result<Said> {
    // Before all else: only Codex keeps its servers, so without it there is nothing to say or to do, whatever
    // else is wrong. Looked for once, and then started by this path.
    let Some(agent) = self::program() else {
        // Not "is not installed": somebody may reach theirs in another way. A fault only for whoever wants to
        // change something in it.
        return match write {
            true => Err(format!("{ABSENT}. Is Codex installed?").into()),
            false => Ok(Said::with(
                format!("bark finds no Codex: {ABSENT}.\n"),
                NOT_INSTALLED,
            )),
        };
    };
    let place = place()?;
    let place = place.as_deref();
    let switch = Switch::at(place)?;
    if wake && let Some(why) = switch.stays() {
        return Err(format!("{} {why}, so nothing changed", switch.shown()).into());
    }
    let (mut said, serves) = serves(&agent, place, write, program)?;
    // Not for a server that somebody turned off: nothing would wake, and they may want nothing of bark now.
    let by_itself = switch.is_unsaid() && serves != Serves::Off;
    let file = switch.shown();
    if !write {
        if by_itself && serves == Serves::Already {
            said = Said::done(
                "bark is in Codex, and nobody has said yet whether it may wake a session. Nothing has changed \
                yet.\n",
            );
        }
        let stands = switch.stands();
        let is_plan = said.code == 0;
        if is_plan {
            said.text.push('\n');
        }
        let will = is_plan && (by_itself || stands == Waking::On);
        said.text.push_str(&match will {
            true => will_wake(&file, folder(place)?.is_dir()),
            false => waking(&stands, serves, &file),
        });
        return Ok(said);
    }
    let turned = match wake {
        true => switch.turn(true),
        false if by_itself => switch.turn_on_if_unsaid(),
        false => Ok(()),
    };
    let stands = switch.stands();
    said.text.push_str(&waking(&stands, serves, &file));
    match turned {
        Err(error) => said.failed = Some(error),
        // For a new server that is said already.
        Ok(()) if (wake || by_itself) && (stands, serves) == (Waking::On, Serves::Already) => said
            .text
            .push_str("Sessions that are open now must be started again for that.\n"),
        Ok(()) => {}
    }
    Ok(said)
}

/// What a yes to the plan costs, and how to have it off. Where Codex has no folder yet there is no place for a no.
fn will_wake(file: &str, has_folder: bool) -> String {
    let when = match has_folder {
        true => "now or later",
        false => "once bark is in Codex",
    };
    format!(
        "bark will then wake an idle Codex session when mail comes for it. Each time is a turn on your account. \
        `bark-codex setup --write --no-wake` turns that off, {when}, in {file}.\n"
    )
}

/// Whether bark wakes a session, and what is missing if it would.
fn waking(stands: &Waking, serves: Serves, file: &str) -> String {
    match (stands, serves) {
        (Waking::On, Serves::Already | Serves::New | Serves::Planned) => {
            format!(
                "bark wakes an idle Codex session when mail comes for it. Each time is a turn on your \
                account. `bark-codex setup --write --no-wake` turns that off, in {file}.\n"
            )
        }
        (Waking::On, Serves::Off) => format!(
            "Waking is turned on, in {file}. bark's server is turned off in Codex, so new sessions are not \
            woken.\n"
        ),
        (Waking::Off, _) => format!(
            "bark does not wake a Codex session: it sees its mail when it calls `inbox`. `bark-codex setup \
            --write --wake` turns that on, in {file}.\n"
        ),
        (Waking::Odd(why), _) => format!("bark does not wake a Codex session: {file} {why}.\n"),
    }
}

/// The part of `setup` about the server.
fn serves(
    agent: &Path,
    place: Option<&str>,
    write: bool,
    program: &Path,
) -> Result<(Said, Serves)> {
    // All is as setup would make it.
    let same = |text: String| Said::with(text, if write { 0 } else { NOTHING_TO_DO });
    let program = checked(program)?;
    let found = || server(agent, Some(program), place);
    let settings = settings(place)?;
    let file = path(&settings);
    let replaced = match found()? {
        Server::Missing => None,
        Server::Current { enabled: true } => {
            return Ok((same("bark is already in Codex.\n".into()), Serves::Already));
        }
        Server::Current { enabled: false } => {
            // Codex reads more files than the user's, and any of them may say it.
            let off = toml::Value::Boolean(false);
            let off = |entry: &toml::Value| entry.get("enabled") == Some(&off);
            // Setup does not turn it on: somebody turned it off.
            let said = match entry(&settings) {
                Ok(Some(entry)) if off(&entry) => format!(
                    "bark is already in Codex, but turned off there: its server has `enabled = false` in \
                    {file}.\n"
                ),
                Ok(_) => format!(
                    "bark is already in Codex, but turned off, and not by {file}: another file that \
                    Codex reads says so.\n"
                ),
                Err(why) => format!(
                    "bark is already in Codex, but turned off. bark cannot tell whether {file} says so, \
                    which {why}.\n"
                ),
            };
            return Ok((same(said), Serves::Off));
        }
        Server::Old { command } => {
            if let Some(why) = stays(&settings, &command) {
                let command = said(&command, true);
                let starts =
                    format!("server `bark` in Codex starts {command}, and it is left alone");
                // Also when it only shows: nobody shall say yes to what `--write` then refuses.
                let changed = if write { ", so nothing changed" } else { "" };
                return Err(format!("the {starts}{changed}: {why}").into());
            }
            Some(command)
        }
        Server::Other => return Err(OTHER.into()),
    };
    let add = add(program, place);
    if !write {
        let plan = plan(&add, replaced.as_deref(), &file);
        return Ok((Said::done(plan), Serves::Planned));
    }
    codex(agent, &add)?;
    let now = found()?;
    if now != (Server::Current { enabled: true }) {
        // Whether `add` wrote it is read from the file, not taken from Codex's word.
        return Err(match entry(&settings) {
            Ok(Some(entry)) if starts(&entry, program) => match now {
                Server::Missing => format!(
                    "bark's server is written to {file}, but Codex says that it has none with that name"
                ),
                _ => format!(
                    "bark's server is written to {file}, but Codex answers with another one: it has a \
                    server `bark` from another file, which comes first and which setup does not change"
                ),
            }
            .into(),
            _ => still("not in", &add),
        });
    }
    // `add` wrote a new entry: comments in the old one are gone with it.
    let replaced = replaced.map(|command| {
        let command = said(&command, true);
        format!(", in place of the one that started {command}")
    });
    let said = format!(
        "bark is in Codex now{}. New sessions have its tools, and sessions that were open before \
        must be started again.\n",
        replaced.unwrap_or_default()
    );
    Ok((Said::done(said), Serves::New))
}

/// What the user's file has for the server `bark`, if anything, or why that cannot be said. No file has
/// nothing.
fn entry(settings: &Path) -> std::result::Result<Option<toml::Value>, String> {
    let file = table(settings, LONGEST).map_err(|no| no.why)?;
    let file = file.unwrap_or_default();
    let entry = file
        .get("mcp_servers")
        .and_then(|servers| servers.get("bark"));
    Ok(entry.cloned())
}

/// Why it cannot be said what a file holds, for after its path.
pub struct NoTable {
    pub why: String,
    /// The system does not let bark read it, so it may hold anything.
    pub is_unread: bool,
}

impl From<&str> for NoTable {
    fn from(why: &str) -> Self {
        Self {
            why: why.into(),
            is_unread: false,
        }
    }
}

/// What a file in the folder of Codex holds, if it is there.
///
/// Only a file is read, and only as far as such a file is ever long: a pipe under that name would never end,
/// and a start of a file is not what it holds.
pub fn table(file: &Path, longest: u64) -> std::result::Result<Option<toml::Table>, NoTable> {
    let text = match read_file(file, longest) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(None),
        Err(NotRead::NotAFile) => return Err("is not a file".into()),
        Err(NotRead::TooLong) => return Err("is too long for a file of Codex".into()),
        Err(NotRead::Failed(error)) => {
            return Err(NoTable {
                why: format!("cannot be read ({error})"),
                is_unread: true,
            });
        }
    };
    let text = String::from_utf8(text).map_err(|_| "is not TOML")?;
    Ok(Some(text.parse().map_err(|_| "is not TOML")?))
}

fn holds(settings: &Path) -> std::result::Result<Holds, String> {
    let is_barks = |entry: &toml::Value| {
        let command = entry.get("command").and_then(toml::Value::as_str);
        let args = entry.get("args").and_then(toml::Value::as_array);
        command
            .zip(args)
            .is_some_and(|(command, args)| is_own(command, args.iter().map(toml::Value::as_str)))
    };
    Ok(match entry(settings)? {
        None => Holds::Nothing,
        Some(entry) if is_barks(&entry) => Holds::Barks,
        Some(_) => Holds::Other,
    })
}

/// Whether an entry with this command and these arguments is bark's, of whichever bark.
fn is_own<'a>(command: &str, args: impl Iterator<Item = Option<&'a str>>) -> bool {
    is_bark(command) && args.eq([Some("mcp")])
}

/// Whether an entry of the file starts this program.
fn starts(entry: &toml::Value, command: &str) -> bool {
    entry.get("command").and_then(toml::Value::as_str) == Some(command)
}

fn still(what: &str, asked: &[impl AsRef<str>]) -> Box<dyn std::error::Error> {
    let asked = shown::command(asked);
    format!("bark is still {what} Codex, though `codex {asked}` did not fail").into()
}

/// Why the entry of another bark stays as it is, if it must: `codex mcp add` writes a new one, and all that
/// somebody set for the old one would be gone. `codex mcp get` shows only some of it, so this reads the file.
/// A file holds no defaults: whatever the entry has beyond what `add` writes is somebody's.
fn stays(settings: &Path, command: &str) -> Option<String> {
    let file = path(settings);
    // Codex reads more files than this one. Nobody here has seen what `add` does to an entry from another.
    let elsewhere = |why: &str| Some(format!("Codex does not have it from {file}, which {why}"));
    let entry = match entry(settings) {
        Ok(Some(entry)) if starts(&entry, command) => entry,
        Ok(None) if matches!(settings.try_exists(), Ok(false)) => {
            return elsewhere("is not there");
        }
        Ok(_) => return elsewhere("has no such entry"),
        // It may be in there.
        Err(why) => {
            return Some(format!(
                "bark cannot tell whether Codex has it from {file}, which {why}"
            ));
        }
    };
    let own = |(name, value): &(&String, &toml::Value)| match name.as_str() {
        "command" | "args" => false,
        "env" => value
            .as_table()
            .is_none_or(|env| env.keys().any(|name| name != PLACE)),
        _ => true,
    };
    let entry = entry.as_table().into_iter().flatten();
    let mut names: Vec<_> = entry.filter(own).map(|(name, _)| name).collect();
    // Not as the file has them, nor as this program was built.
    names.sort_unstable();
    (!names.is_empty()).then(|| {
        let names = names.iter().map(|name| format!("`{}`", said(name, false)));
        let names = names.collect::<Vec<_>>().join(", ");
        format!(
            "somebody set {names} for it, which `codex mcp add` would drop. `bark setup codex --remove` \
            takes it out"
        )
    })
}

fn plan(add: &[String], replaced: Option<&str>, file: &str) -> String {
    let replaced = replaced.map(|command| {
        let command = said(command, true);
        format!("It would replace the server `bark` that is there now, which starts {command}.\n")
    });
    // A line for a shell is one only as long as nothing in it had to be written out.
    let server = if add.iter().all(|arg| visible(arg, true) == *arg) {
        "The server:"
    } else {
        "The server, with what a terminal would not show written out, so not to be typed as it stands:"
    };
    format!(
        "bark needs a server in Codex. Nothing has changed yet.\n\n\
        {server}\n\ncodex {}\n\n\
        Codex keeps it in {file}.\n{}",
        shown::command(add),
        replaced.unwrap_or_default(),
    )
}

/// What `codex` gets to add the server.
fn add(program: &str, place: Option<&str>) -> Vec<String> {
    let mut add = vec!["mcp".to_owned(), "add".into(), "bark".into()];
    if let Some(place) = place {
        add.extend(["--env".into(), format!("{PLACE}={place}")]);
    }
    add.extend(["--".into(), program.into(), "mcp".into()]);
    add
}

/// Where this Codex is kept, if not in the usual place.
pub fn place() -> Result<Option<String>> {
    let Some(place) = std::env::var_os(PLACE).filter(|place| !place.is_empty()) else {
        return Ok(None);
    };
    // A server reads it, in a folder of its own.
    if !Path::new(&place).is_absolute() {
        return Err(format!("{PLACE} is not a full path, so nothing changed").into());
    }
    let place = place.into_string();
    Ok(Some(place.map_err(|_| {
        format!("{PLACE} is not UTF-8, so nothing changed")
    })?))
}

/// The folder of the Codex that is kept there.
pub fn folder(place: Option<&str>) -> Result<PathBuf> {
    Ok(match place {
        Some(place) => PathBuf::from(place),
        None => home().ok_or("HOME is not set")?.join(".codex"),
    })
}

/// The file in which Codex keeps the servers of its user.
fn settings(place: Option<&str>) -> Result<PathBuf> {
    Ok(folder(place)?.join("config.toml"))
}

/// Whether a program with this path is bark, wherever it is.
fn is_bark(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name == "bark")
}

/// Whether this is a file that can be run. A folder has the same bit.
pub fn runs(program: &Path) -> bool {
    let runs = |file: fs::Metadata| file.is_file() && file.permissions().mode() & 0o111 != 0;
    fs::metadata(program).is_ok_and(runs)
}

/// The path of bark as an entry may have it. Codex starts it from the folder of each session and with a PATH of
/// its own, so only a full path says which file is meant. And it must be there: Codex does not say when it is not.
fn checked(program: &Path) -> Result<&str> {
    let text = program.to_str().ok_or("the path of bark is not UTF-8")?;
    let shown = path(program);
    if !program.is_absolute() {
        return Err(format!("{shown} is not the full path of bark, {UNCHANGED}").into());
    }
    if !is_bark(text) {
        // It would not know its own entry again.
        return Err(format!("{shown} must have the name `bark`, {UNCHANGED}").into());
    }
    if !runs(program) {
        return Err(format!("{shown} is no program that can be run, {UNCHANGED}").into());
    }
    Ok(text)
}

/// For a bug report: the version of Codex after `agent: `, then how bark's server stands there. Only sentences
/// from here, and the number of the version: Codex prints the variables of an entry in full and repeats its files
/// in its errors, and none of that belongs in a report.
pub fn state(program: Option<&Path>) -> String {
    // Every machine gets every extension, so this is the usual case.
    let Some(codex) = self::program() else {
        return "agent: not found\n".into();
    };
    let asked = |args: &[&str]| ask(started(&codex).args(args), AGENT, MOST);
    let said = match asked(&["--version"]) {
        Ok(answer) => answer,
        // It was found, so what is missing is the program that it is written for.
        Err(Unanswered::Missing | Unanswered::Unstarted) => {
            return "agent: does not start\n".into();
        }
        // It is not asked a second time.
        Err(Unanswered::Silent) => return "agent: does not answer\n".into(),
    };
    // `codex-cli 0.180.0`, and only a line that is that as a whole: a number somewhere in what Codex prints may
    // be anything.
    let version = |line| str::strip_prefix(line, "codex-cli ").filter(|it| is_version(it));
    let agent = said.lines().find_map(version);
    let agent = agent.unwrap_or("says nothing");
    let stands = stands(asked(&GET), program.and_then(Path::to_str));
    let switch = place().and_then(|place| Switch::at(place.as_deref()));
    let waking = match switch.map(|switch| switch.stands()) {
        Ok(Waking::On) => "on",
        Ok(Waking::Off) => "off",
        Ok(Waking::Odd(_)) | Err(_) => "not understood",
    };
    format!("agent: {agent}\nServer: {stands}\nWaking: {waking}\n")
}

/// How bark's server stands in Codex, in one of a few fixed sentences.
fn stands(answer: std::result::Result<Answer, Unanswered>, program: Option<&str>) -> &'static str {
    let Ok(answer) = answer else {
        return "Codex fails";
    };
    let Ok(place) = place() else {
        return "not understood";
    };
    let place = place.as_deref();
    if !answer.well {
        // Where it wrote more than was kept, the last line that was kept is not its last line.
        if answer.aside_cut {
            return "not understood";
        }
        // As `server` tells them apart. What Codex wrote is compared here, and goes nowhere.
        return match answer.aside.lines().next_back() == Some(NO_SERVER) {
            true => "missing",
            false => "Codex fails",
        };
    }
    let stands = |program: Option<&str>| understood(&answer.said, place, program);
    match stands(program) {
        Ok(Server::Missing) => "missing",
        Ok(Server::Current { enabled: true }) => "starts this bark",
        Ok(Server::Current { enabled: false }) => "starts this bark, turned off",
        // For `setup` it is another one, by its text. But a report says how things are, and a link to this
        // bark starts it, unless the entry is another one for its place too.
        Ok(Server::Old { command }) => {
            let is_this = program.is_some_and(|program| same_program(&command, program));
            match stands(Some(&command)) {
                Ok(Server::Current { enabled: true }) if is_this => {
                    "starts this bark, by another path"
                }
                Ok(Server::Current { enabled: false }) if is_this => {
                    "starts this bark, by another path, turned off"
                }
                _ => "starts another bark than this one",
            }
        }
        Ok(Server::Other) => "another server has the name",
        Err(_) => "not understood",
    }
}

/// Asks Codex, which may keep its servers in more than one file.
fn server(agent: &Path, program: Option<&str>, place: Option<&str>) -> Result<Server> {
    let ran = ran(agent, &GET)?;
    let wrote = String::from_utf8_lossy(&ran.stderr);
    if !ran.status.success() && wrote.lines().next_back() == Some(NO_SERVER) {
        return Ok(Server::Missing);
    }
    understood(&printed(&GET, &ran)?, place, program)
}

/// What Codex printed about its server `bark`, read. `program` is the path of the bark that asks. By the text:
/// `setup` writes the path that it was given, and says so when another one is there.
fn understood(answer: &str, place: Option<&str>, program: Option<&str>) -> Result<Server> {
    let odd = |why: &str| {
        let asked = shown::command(&GET);
        format!("`codex {asked}` said something else than expected ({why}), {UNCHANGED}")
    };
    // Not the error's own text: it repeats what it found, and Codex prints the variables of an entry in full.
    let server: Map<String, Value> = serde_json::from_str(answer).map_err(|error| {
        let (line, column) = (error.line(), error.column());
        odd(&format!(
            "no entry as JSON, at line {line}, column {column}"
        ))
    })?;
    let enabled = server.get("enabled").and_then(Value::as_bool);
    let enabled = enabled.ok_or_else(|| odd("no `enabled`"))?;
    let transport = server.get("transport").and_then(Value::as_object);
    let transport = transport.ok_or_else(|| odd("no `transport`"))?;
    if transport.get("type") != Some(&"stdio".into()) {
        return Ok(Server::Other);
    }
    let command = transport.get("command").and_then(Value::as_str);
    let command = command.ok_or_else(|| odd("no `command`"))?;
    let args = transport.get("args").and_then(Value::as_array);
    let args = args.ok_or_else(|| odd("no `args`"))?;
    let names = match transport.get("env") {
        None | Some(Value::Null) => None,
        Some(Value::Object(env)) => match env.get(PLACE) {
            None => None,
            Some(place) => Some(
                place
                    .as_str()
                    .ok_or_else(|| odd("a place that is no text"))?,
            ),
        },
        Some(_) => return Err(odd("an `env` that is no table").into()),
    };
    if !is_own(command, args.iter().map(Value::as_str)) {
        return Ok(Server::Other);
    }
    Ok(if Some(command) == program && names == place {
        Server::Current { enabled }
    } else {
        Server::Old {
            command: command.into(),
        }
    })
}

/// Has `codex` do it, and gives what it printed.
fn codex(agent: &Path, args: &[impl AsRef<str>]) -> Result<String> {
    printed(args, &ran(agent, args)?)
}

/// The `codex` that the PATH names, by its full path: it is started from another folder than this one, and it
/// shall be the file that was found, not whatever has its name where this runs.
pub fn program() -> Option<PathBuf> {
    on_path("codex", std::env::var_os("PATH").as_deref())
}

/// Starts the `codex` that was found, from the root, with the folders in full that it is told of: one that is no
/// full path is meant from where somebody stands.
///
/// Codex lays the settings of a project over the user's: of the folder it runs in and those above it, if the user
/// trusts them. But `add` and `remove` write only the user's. From the root no project is in the way, so setup sees
/// what it changes. No option of Codex 0.180.0 turns that off. What is left are files that only an administrator
/// writes, for the whole machine: setup does not handle them, and says so when Codex still answers otherwise after a
/// change.
pub fn started(agent: &Path) -> Command {
    let mut codex = Command::new(agent);
    codex.current_dir("/");
    let own = std::env::var_os(PLACE).filter(|place| !place.is_empty());
    for (name, folder) in [(PLACE, own.map(|own| whole(own.into()))), ("HOME", home())] {
        if let Some(folder) = folder {
            codex.env(name, folder);
        }
    }
    codex
}

fn home() -> Option<PathBuf> {
    std::env::home_dir().map(whole)
}

fn whole(folder: PathBuf) -> PathBuf {
    std::path::absolute(&folder).unwrap_or(folder)
}

/// However it ended.
fn ran(agent: &Path, args: &[impl AsRef<str>]) -> Result<Output> {
    let mut codex = started(agent);
    codex
        .args(args.iter().map(AsRef::as_ref))
        .stdin(Stdio::null());
    let ran = codex.output().map_err(|error| {
        format!("`codex` does not start: {error}. Is Codex installed, and on the PATH?")
    })?;
    Ok(ran)
}

fn printed(args: &[impl AsRef<str>], ran: &Output) -> Result<String> {
    if ran.status.success() {
        return Ok(String::from_utf8_lossy(&ran.stdout).into_owned());
    }
    // Codex repeats what its files say, so it is led in and moved in.
    let said = shown::moved_in(&String::from_utf8_lossy(&ran.stderr));
    let asked = shown::command(args);
    Err(format!("`codex {asked}` failed. Codex said:{said}").into())
}
