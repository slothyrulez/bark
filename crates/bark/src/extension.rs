//! Hands over to an extension: the program `bark-<agent>` that lies next to bark and knows one agent program.
//! Only there. A program of that name somewhere on the `PATH` is not bark's.

use std::collections::BTreeSet;
use std::error::Error;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use bark_node::{Answer, CONTRACT, Unanswered, ask, is_version};

use crate::private::{HIDDEN, Names, is_known};

/// How long an extension may take to say which one it is, and to say how its agent program is set up. For
/// that it asks the agent program, with a limit of its own: `AGENT` in the `setup.rs` of `bark-claude` and of
/// `bark-codex`, which come to 7 and 9 seconds at most. Whoever changes one looks at the others.
const VERSION: Duration = Duration::from_secs(5);
const STATE: Duration = Duration::from_secs(10);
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

/// Runs it in place of this process. A hook is known by its process, and what the agent program writes to it
/// and its exit code must arrive as they are.
pub fn run(name: &str, args: &[&str]) -> Result<ExitCode, Box<dyn Error>> {
    let mut program = with_bark(name)?;
    let error = program.args(args).exec();
    let file = Path::new(program.get_program()).display();
    Err(match error.kind() {
        ErrorKind::NotFound => format!(
            "the program `bark-{name}` is missing: {file}. It comes with bark and belongs next to it. \
            Install bark again, with the `install.sh` of the same release or with `make install`"
        ),
        _ => format!("{file} does not start: {error}"),
    }
    .into())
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
    let file = file(name).map_err(|_| "does not start")?;
    // Whoever may write it decides what it does, with all that this user may do. Not so for the group: where each
    // user has a group of their own, every program they build or install is open to it, bark too.
    let open = |file: std::fs::Metadata| file.permissions().mode() & 0o002 != 0;
    if file.metadata().is_ok_and(open) {
        return Err("everybody can write this file, so it was not started".into());
    }
    let mut program = Command::new(file);
    let answer = slowly(name, program.arg("--version"), VERSION).map_err(unanswered)?;
    // Two lines and nothing else. Its name and a number is what most programs say: the second line is what
    // only an extension says, with the number of what bark may expect of it.
    let mut lines = answer.said.split('\n');
    let (own, contract) = (lines.next(), lines.next());
    let whole = answer.well && lines.eq([""]);
    let own = own.and_then(|own| own.strip_prefix(&format!("bark-{name} ")));
    let contract = contract.and_then(|line| line.strip_prefix("bark extension "));
    let is_number =
        |it: &&str| (1..=5).contains(&it.len()) && it.bytes().all(|it| it.is_ascii_digit());
    match (own.and_then(own_version), contract.filter(is_number)) {
        (Some(own), Some(contract)) if whole && contract == CONTRACT.to_string() => Ok(own),
        (Some(own), Some(_)) if whole => Err(format!("{own}, made for another bark")),
        _ => Err("not an extension of bark".into()),
    }
}

/// What an extension says after its name, as a report shows it: `0.2.0`, or `0.2.0 (1a2b3c4)` with the commit it
/// was built from, `-dirty` after it if files were changed. Nothing else fits, so that nothing else is shown.
fn own_version(said: &str) -> Option<String> {
    let (version, commit) = match said.split_once(' ') {
        Some((version, commit)) => (version, Some(commit)),
        None => (said, None),
    };
    let is_commit = |commit: &str| {
        let commit = commit.strip_prefix('(').and_then(|it| it.strip_suffix(')'));
        let commit = commit.map(|it| it.strip_suffix("-dirty").unwrap_or(it));
        let fits = |it: u8| it.is_ascii_digit() || (b'a'..=b'f').contains(&it);
        commit.is_some_and(|it| (7..=40).contains(&it.len()) && it.bytes().all(fits))
    };
    if !is_version(version) || !commit.is_none_or(is_commit) {
        return None;
    }
    let commit = commit.map(|commit| format!(" {commit}"));
    Some(shown(version) + &commit.unwrap_or_default())
}

/// A version, with the word that it has before a release only if bark knows that word.
fn shown(version: &str) -> String {
    let Some((numbers, early)) = version.split_once('-') else {
        return version.into();
    };
    let word = early.trim_end_matches(|it: char| it == '.' || it.is_ascii_digit());
    match is_known(word) {
        true => version.into(),
        false => format!("{numbers}-{HIDDEN}"),
    }
}

fn unanswered(why: Unanswered) -> &'static str {
    match why {
        Unanswered::Missing => "missing",
        Unanswered::Unstarted => "does not start",
        Unanswered::Silent => "does not answer",
    }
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
    let said = match slowly(name, program.arg("state"), STATE) {
        Ok(Answer {
            said, well: true, ..
        }) => said,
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
    let more = lines.count();
    if more > 0 {
        kept.push(format!("… ({more} more lines)"));
    }
    State { agent, lines: kept }
}

/// A report is sent to others and read on a terminal: only letters, digits and signs that show as themselves and
/// in their place, and not more of them than a sentence has.
fn clean(line: &str) -> String {
    let shows = |it: &char| *it == ' ' || it.is_ascii_graphic();
    line.chars().filter(shows).take(LONGEST).collect()
}

/// Asks, and tells whoever waits for it when that takes long.
fn slowly(name: &str, program: &mut Command, patience: Duration) -> Result<Answer, Unanswered> {
    let (done, waits) = channel::<()>();
    let waiting = format!("bark: waiting for bark-{name}");
    std::thread::spawn(move || {
        if waits.recv_timeout(SLOW) == Err(RecvTimeoutError::Timeout) {
            eprintln!("{waiting}");
        }
    });
    let answer = ask(program, patience, MOST);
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
