//! Hands over to an extension: the program `bark-<agent>` that lies next to bark and knows one agent program.
//! Only there. A program of that name somewhere on the `PATH` is not bark's.

use std::collections::BTreeSet;
use std::error::Error;
use std::io::{ErrorKind, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use bark_node::{
    Answer, CONTRACT, NOT_INSTALLED, NOTHING_TO_DO, STATE_PATIENCE, Unanswered, WAKE_NOT_YET,
    WAKE_OFF, WAKE_PATIENCE, WOULD_WAKE_PATIENCE, ask_while, is_version,
};

use bark_node::received::Reads;

use crate::private::{Names, own_version, shown};
use crate::setup::Stands;

/// How long an extension may take to say which one it is. For how its agent program is set up bark waits
/// `STATE_PATIENCE`, and the extensions know how much of that is theirs.
const VERSION: Duration = Duration::from_secs(5);
/// After this long, somebody who waits is told for what.
const SLOW: Duration = Duration::from_secs(1);
/// What is kept of an answer: bytes, then lines and the characters of each.
const MOST: usize = 16 * 1024;
const LINES: usize = 20;
const LONGEST: usize = 200;

/// What an extension says in place of the version of its agent program.
const UNSAID: [&str; 4] = [
    "not found",
    "does not start",
    "does not answer",
    "says nothing",
];

/// How long an extension may take to say what its `setup` would do, when bark asks all of them.
const PLAN: Duration = Duration::from_secs(10);

/// Runs it in place of this process. A hook is known by its process, and what the agent program writes to it
/// and its exit code must arrive as they are.
pub fn run(name: &str, args: &[&str]) -> Result<ExitCode, Box<dyn Error>> {
    let mut program = with_bark(name)?;
    let error = program.args(args).exec();
    Err(unstarted(name, &program, &error))
}

/// The extension that somebody named on a command line, once it has said that it is one, as for a report. The
/// name is theirs: nothing is started unless a file next to bark has it, and it is not shown as it is.
pub fn named(name: &str) -> Result<&str, Box<dyn Error>> {
    let all = all();
    // One that is there and cannot be run gets its own reason below.
    let lies = || is_name(name) && file(name).is_ok_and(|file| file.exists());
    if !all.iter().any(|it| it == name) && !lies() {
        if name == crate::claude::NAME {
            // The one that comes with every bark. Whoever starts it says where it is missing and what brings it.
            return Ok(name);
        }
        let name = bark_node::shown::said(name, false);
        // Not "the parts of bark": none of them was asked which one it is.
        let has: Vec<_> = all.iter().map(|it| format!("`bark-{it}`")).collect();
        return Err(if has.is_empty() {
            format!("no part of bark is for {name}: no program with such a name lies next to bark")
        } else {
            let has = has.join(", ");
            format!("no part of bark is for {name}. Programs with such a name next to bark: {has}")
        }
        .into());
    }
    version(name).map_err(|why| format!("`bark-{name}` is left alone: {why}"))?;
    Ok(name)
}

/// Starts its `setup` and waits for it: what it says goes where the words of bark go, and the number that it
/// ended with is its word. It is asked and answers, so it gets nothing to read. bark waits, and is not replaced
/// by it, because it has something to do afterwards.
pub fn waits(name: &str, args: &[&str]) -> Result<u8, Box<dyn Error>> {
    let mut program = with_bark(name)?;
    let ended = program.args(args).stdin(Stdio::null()).status();
    let ended = ended.map_err(|error| unstarted(name, &program, &error))?;
    code(name, ended)
}

/// Has it take bark out of its agent program, for when bark goes through all of them. What it says goes on when it
/// is done, unless it ended with [`NOT_INSTALLED`]: that nothing of bark is where nothing is is not worth a word.
/// Its faults go on at once. Without a limit of time: stopped half way, it would leave half of bark there.
pub fn removes(name: &str) -> Result<u8, Box<dyn Error>> {
    let mut program = with_bark(name)?;
    program.args(["setup", "--remove"]).stdin(Stdio::null());
    let ended = program.stderr(Stdio::inherit()).output();
    let ended = ended.map_err(|error| unstarted(name, &program, &error))?;
    if ended.status.code() != Some(NOT_INSTALLED.into()) {
        // Whoever read it may have gone away. The next one is still to be asked.
        let mut stdout = std::io::stdout();
        let _ = stdout
            .write_all(&ended.stdout)
            .and_then(|()| stdout.flush());
    }
    code(name, ended.status)
}

fn code(name: &str, ended: ExitStatus) -> Result<u8, Box<dyn Error>> {
    let Some(code) = ended.code() else {
        // Something ended it. What it had shown until then is nothing that anybody could say yes to.
        let signal = ended.signal().map(|signal| format!(", by signal {signal}"));
        let signal = signal.unwrap_or_default();
        return Err(format!("`bark-{name}` was ended before it was done{signal}").into());
    };
    Ok(u8::try_from(code).unwrap_or(1))
}

/// What an extension said when bark asked what its `setup` would do.
pub enum Look {
    /// What it would do, as it shows it.
    Plan(String),
    /// Nothing, because all is there: its line about that.
    In(String),
    /// Its agent program is not on this computer.
    NotFound,
    /// It could not say, and why.
    Cannot(String),
}

impl Look {
    /// How bark stands there by this answer.
    pub fn stands(&self) -> Option<Stands> {
        match self {
            Self::Plan(_) => Some(Stands::NotIn),
            Self::In(_) => Some(Stands::In),
            Self::NotFound => Some(Stands::NotFound),
            Self::Cannot(_) => None,
        }
    }
}

/// Asks an extension, which [`version`] has shown to be one, what its `setup` would do. For when bark asks all
/// of them and shows the answers together: so each has a limit of time and of length, and what it says is kept
/// and not shown here. Which of three it is that are no fault, the extension says with how it ends.
pub fn looks(name: &str) -> Look {
    let asked = format!("`bark-{name} setup`");
    let cannot = |why: &str| Look::Cannot(format!("`bark-{name}` {why}"));
    let Ok(mut program) = with_bark(name) else {
        return cannot("does not start");
    };
    let answer = match slowly(name, program.arg("setup"), PLAN, &|| true) {
        Ok(answer) => answer,
        Err(Unanswered::Silent) => {
            let seconds = PLAN.as_secs();
            return Look::Cannot(format!("{asked} did not answer within {seconds} seconds"));
        }
        Err(why) => return cannot(unanswered(why)),
    };
    let code = answer.code.and_then(|code| u8::try_from(code).ok());
    Look::Cannot(match code {
        Some(0) if answer.cut => format!(
            "its plan is longer than bark shows here. `bark setup {name}` shows it, and `bark setup {name} \
            --write` adds it"
        ),
        Some(0) if answer.said.trim().is_empty() => format!("{asked} showed nothing"),
        Some(0) => return Look::Plan(answer.said),
        Some(NOTHING_TO_DO) => return Look::In(answer.said),
        Some(NOT_INSTALLED) => return Look::NotFound,
        // Its own reason, which it starts as bark starts a fault. What leads it in here says whose it is.
        _ => match answer.aside.trim_end() {
            "" => match answer.code {
                Some(code) => format!("{asked} ended with {code} and gave no reason"),
                None => format!("{asked} was ended before it was done"),
            },
            why => why.strip_prefix("bark: ").unwrap_or(why).into(),
        },
    })
}

/// Whether the extension for this agent program lies next to bark and is one of this bark, for when bark goes
/// through all that it knows. `None` if there is none and need not be: only the one for Claude Code comes with
/// every bark.
pub fn part(name: &str) -> Option<Result<(), String>> {
    let lies = file(name).is_ok_and(|file| file.exists());
    if !lies && name != crate::claude::NAME {
        return None;
    }
    Some(match (lies, file(name)) {
        (false, Ok(file)) => Err(missing(name, &file)),
        _ => version(name)
            .map(|_| ())
            .map_err(|why| format!("`bark-{name}` is left alone: {why}")),
    })
}

fn missing(name: &str, file: &Path) -> String {
    // The folder has the name that somebody gave it.
    let file = bark_node::shown::path(file);
    format!(
        "the program `bark-{name}` is missing: {file}. It comes with bark and belongs next to it. Install bark \
        again, with the `install.sh` of the same release or with `make install`"
    )
}

fn unstarted(name: &str, program: &Command, error: &std::io::Error) -> Box<dyn Error> {
    let file = Path::new(program.get_program());
    match error.kind() {
        ErrorKind::NotFound => missing(name, file),
        _ => format!("{} does not start: {error}", bark_node::shown::path(file)),
    }
    .into()
}

/// The agents whose extension lies next to bark, by the names of the files. It starts none of them: the folder
/// may hold a program of somebody else that has such a name.
pub fn all() -> Vec<String> {
    let bark = std::env::current_exe().ok();
    let real = bark.as_ref().and_then(|bark| bark.canonicalize().ok());
    let mut names = BTreeSet::new();
    for folder in [bark, real].iter().flatten().filter_map(|it| it.parent()) {
        for file in folder.read_dir().into_iter().flatten().flatten() {
            let name = file.file_name();
            let name = name.to_str().and_then(|name| name.strip_prefix("bark-"));
            if let Some(name) = name.filter(|name| is_name(name) && runs(&file.path())) {
                names.insert(name.to_owned());
            }
        }
    }
    names.into_iter().collect()
}

/// As the installer takes them: small letters and digits, in parts with `-` between them.
fn is_name(name: &str) -> bool {
    let is_part = |part: &str| {
        let fits = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
        !part.is_empty() && part.bytes().all(fits)
    };
    name.split('-').all(is_part)
}

fn runs(file: &Path) -> bool {
    file.metadata()
        .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

/// Which one it is, such as `0.2.0 (1a2b3c4)`, or in a few words why that is not known or why it is not asked
/// more. For a bug report: an update that stopped half way leaves an older or a newer one.
///
/// This is the first question to a file that only has the right name, so it is the one that every program
/// knows, without a path of the user. Until the answer is that of an extension, nothing else is asked.
pub fn version(name: &str) -> Result<String, String> {
    version_while(name, &|| true).unwrap_or_else(|why| Err(unanswered(why).into()))
}

/// As [`version`], and it gives up when `goes_on` says no. `Err` when the file did not answer, so that nobody
/// knows which one it is.
fn version_while(
    name: &str,
    goes_on: &dyn Fn() -> bool,
) -> Result<Result<String, String>, Unanswered> {
    let file = file(name).map_err(|_| Unanswered::Unstarted)?;
    // Whoever may write it decides what it does, with all that this user may do. Not so for the group: where each
    // user has a group of their own, every program they build or install is open to it, bark too.
    let open = |file: std::fs::Metadata| file.permissions().mode() & 0o002 != 0;
    if file.metadata().is_ok_and(open) {
        return Ok(Err(
            "everybody can write this file, so it was not started".into()
        ));
    }
    let mut program = Command::new(file);
    let answer = slowly(name, program.arg("--version"), VERSION, goes_on)?;
    // Two lines and nothing else. Its name and a number is what most programs say: the second line is what
    // only an extension says, with the number of what bark may expect of it.
    let mut lines = answer.said.split('\n');
    let (own, contract) = (lines.next(), lines.next());
    let whole = answer.well && lines.eq([""]);
    let own = own.and_then(|own| own.strip_prefix(&format!("bark-{name} ")));
    let contract = contract.and_then(|line| line.strip_prefix("bark extension "));
    let is_number =
        |it: &&str| (1..=5).contains(&it.len()) && it.bytes().all(|it| it.is_ascii_digit());
    Ok(
        match (own.and_then(own_version), contract.filter(is_number)) {
            (Some(own), Some(contract)) if whole && contract == CONTRACT.to_string() => Ok(own),
            (Some(own), Some(_)) if whole => Err(format!("{own}, made for another bark")),
            _ => Err("not an extension of bark".into()),
        },
    )
}

fn unanswered(why: Unanswered) -> &'static str {
    match why {
        Unanswered::Missing => "missing",
        Unanswered::Unstarted => "does not start",
        Unanswered::Silent => "does not answer",
    }
}

/// How long an extension may take to say how the rule for received files stands. It reads two files.
const READS: Duration = Duration::from_secs(2);

/// Whether the sessions of an agent program can read what other agents sent, as its extension says. `None` where bark is not in
/// it, and where the extension does not say: an older one does not know the question.
pub fn reads(name: &str) -> Option<Reads> {
    part(name)?.ok()?;
    let mut program = with_bark(name).ok()?;
    let answer = slowly(name, program.arg("reads"), READS, &|| true).ok()?;
    Reads::of(answer.said.trim_end()).filter(|_| answer.well)
}

/// What an extension says about its agent program, for a bug report.
pub struct State {
    /// The version of the agent program, or why there is none.
    pub agent: String,
    pub lines: Vec<String>,
}

/// Asks an extension, which [`version`] has shown to be one. Its first line is `agent: ` and a version; the others
/// are sentences of its own. None of it goes into a report as it is.
pub fn state(name: &str, names: &mut Names) -> State {
    let unsaid = |why: &str| State {
        agent: "not said".into(),
        lines: vec![format!("`state` {why}.")],
    };
    let Ok(mut program) = with_bark(name) else {
        return unsaid("does not start");
    };
    let said = match slowly(name, program.arg("state"), STATE_PATIENCE, &|| true) {
        Ok(said @ Answer { well: true, .. }) => said,
        Ok(_) => return unsaid("failed"),
        Err(why) => return unsaid(unanswered(why)),
    };
    let mut lines = said.lines().map(clean).peekable();
    let agent = lines.next_if(|line| line.starts_with("agent: "));
    let agent = match agent
        .as_deref()
        .and_then(|line| line.strip_prefix("agent: "))
    {
        Some(agent) if UNSAID.contains(&agent) => agent.to_owned(),
        // Whatever the extension took for one.
        Some(agent) if is_version(agent) => shown(agent),
        Some(_) => "not a version".into(),
        None => "says nothing".into(),
    };
    let mut kept = Vec::new();
    for line in lines.by_ref().take(LINES) {
        kept.push(names.text(&line));
    }
    // Of an answer that was cut, bark has not read the rest: there were at least so many lines.
    let more = match lines.count() {
        0 => None,
        more => Some(format!("{more} more lines")),
    };
    let cut = said.cut.then(|| format!("cut after {} KiB", MOST / 1024));
    let left_out: Vec<_> = more.into_iter().chain(cut).collect();
    if !left_out.is_empty() {
        kept.push(format!("… ({})", left_out.join(", ")));
    }
    State { agent, lines: kept }
}

/// A report is sent to others and read on a terminal: only letters, digits and signs that show as themselves and
/// in their place, and not more of them than a sentence has.
fn clean(line: &str) -> String {
    let shows = |it: &char| *it == ' ' || it.is_ascii_graphic();
    line.chars().filter(shows).take(LONGEST).collect()
}

/// What an extension answers when bark asks it to wake the session of its agent program, or whether it would:
/// by how it ends, with 0, with [`WAKE_OFF`], with [`WAKE_NOT_YET`], or in any other way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Woke {
    Yes,
    No,
    /// Not now, and perhaps later: it needs something first, or its agent program did not answer it in time.
    NotYet,
    /// Nothing in time. The computer may be busy just now, which says nothing about whether it wakes.
    Silent,
    /// Not now and not later: its user turned waking off, what wakes the others does not run in this session, or nobody knows
    /// which conversation it would be.
    Off,
}

/// Whether the extension for this agent wakes a session when bark asks it to. `thread` is the conversation of
/// the session, for an agent program that names it. It is asked like this before anything waits for mail: once,
/// or again when it said "not yet" or nothing in time. It must start nothing for the answer: every session
/// of every agent program asks.
///
/// First which program it is, as before every other question: one that is no extension, or one made for
/// another bark, is asked nothing more.
pub fn would_wake(name: &str, thread: Option<&str>, goes_on: &dyn Fn() -> bool) -> Woke {
    let would = match version_while(name, goes_on) {
        Ok(Ok(_)) => {
            let ask = ["wake", "--ask"];
            woke(name, &ask, thread, WOULD_WAKE_PATIENCE, goes_on)
        }
        Ok(Err(_)) => Ok(Woke::No),
        Err(why) => Err(why),
    };
    would.unwrap_or_else(|why| match why {
        Unanswered::Silent => Woke::Silent,
        Unanswered::Missing | Unanswered::Unstarted => Woke::No,
    })
}

/// Has the extension wake the session: there is mail for it. It gets no word of the mail.
pub fn wake(name: &str, thread: Option<&str>, goes_on: &dyn Fn() -> bool) -> Woke {
    woke(name, &["wake"], thread, WAKE_PATIENCE, goes_on).unwrap_or_else(|why| match why {
        // It may have told the session before bark ended it, or not.
        Unanswered::Silent => Woke::Silent,
        // What did not start has told nobody. An update may be putting it there just now.
        Unanswered::Missing | Unanswered::Unstarted => Woke::NotYet,
    })
}

fn woke(
    name: &str,
    args: &[&str],
    thread: Option<&str>,
    patience: Duration,
    goes_on: &dyn Fn() -> bool,
) -> Result<Woke, Unanswered> {
    let mut program = with_bark(name).map_err(|_| Unanswered::Unstarted)?;
    program.args(args);
    if let Some(thread) = thread {
        program.args(["--thread", thread]);
    }
    // Nothing of what it prints is used, and so nothing is kept.
    let answer = ask_while(&mut program, patience, 0, goes_on)?;
    Ok(match answer.code {
        Some(0) => Woke::Yes,
        Some(code) if code == i32::from(WAKE_OFF) => Woke::Off,
        Some(code) if code == i32::from(WAKE_NOT_YET) => Woke::NotYet,
        _ => Woke::No,
    })
}

/// Asks, and tells whoever waits for it when that takes long.
fn slowly(
    name: &str,
    program: &mut Command,
    patience: Duration,
    goes_on: &dyn Fn() -> bool,
) -> Result<Answer, Unanswered> {
    let (done, waits) = channel::<()>();
    let waiting = format!("bark: waiting for bark-{name}");
    std::thread::spawn(move || {
        if waits.recv_timeout(SLOW) == Err(RecvTimeoutError::Timeout) {
            eprintln!("{waiting}");
        }
    });
    let answer = ask_while(program, patience, MOST, goes_on);
    drop(done);
    answer
}

/// The extension for this agent: next to bark, or next to the real file when bark was started through a link,
/// as on a Mac. Always a full path, so that no other program of that name is found.
pub fn program(name: &str) -> std::io::Result<Command> {
    file(name).map(Command::new)
}

fn file(name: &str) -> std::io::Result<PathBuf> {
    let bark = std::env::current_exe()?;
    let beside = |bark: &Path| bark.with_file_name(format!("bark-{name}"));
    let real = bark.canonicalize().ok().map(|real| beside(&real));
    let places = [Some(beside(&bark)), real];
    // As `all` finds them: one that can be run, in either place. Else one that is there, so that whoever starts
    // it hears what is wrong with it. Else it is missing next to the real bark, where the installer puts both.
    let found = |fits: fn(&Path) -> bool| places.iter().flatten().find(|it| fits(it));
    let found = found(runs).or_else(|| found(|it| it.exists()));
    let found = found.or_else(|| places.iter().flatten().next_back());
    Ok(found.cloned().unwrap_or_else(|| beside(&bark)))
}

/// With the bark that starts it as its first argument: the agent program gets that path, and it starts the node.
fn with_bark(name: &str) -> std::io::Result<Command> {
    let mut program = program(name)?;
    program.arg("--bark").arg(std::env::current_exe()?);
    Ok(program)
}
