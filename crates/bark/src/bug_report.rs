//! `bark report`: one file for whoever looks for a bug. It says what happened, holds nothing private,
//! and goes nowhere by itself. Whatever is broken, it says so and goes on.

use std::fs::File;
use std::io::{self, ErrorKind, Read as _, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use bark_node::{
    Config, Folders, History, LinkState, MachineKey, NOT_KNOWN, Presence, Reply, Request,
    SessionName, Status, Step, Track, VERSION, shown,
};
use jiff::Timestamp;
use rustix::system::uname;

use crate::extension;
use crate::private::{self, HIDDEN, Names, own_version_or_hidden};
use crate::report::{Done, ask_if_running, print, unwoken};
use crate::words::refused;

const MESSAGES: usize = 50;
const LINES: usize = 200;
/// Of the end of the log, in bytes.
const END: u64 = 64 * 1024;

pub fn write() -> Done {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let mut names = Names::default();
    let (node, status, log) = ask(&mut names);
    let (versions, extensions) = versions(&node, &mut names);
    let mut parts = vec![("Versions".to_owned(), versions)];
    parts.extend(extensions);
    parts.extend([
        ("Settings".into(), settings(&folders, &mut names)),
        ("Status".into(), status),
        (format!("The newest {MESSAGES} messages"), log),
        (
            format!("The last {LINES} lines of the log"),
            end(&folders, &mut names),
        ),
    ]);
    let mut text = format!(
        "bark report\n\nNo text of a message is in it. Names, addresses and keys have numbers instead. \
        {HIDDEN} stands for a\nword that bark does not know, which may be private. What stays: when messages were sent, and how long they\nare. All times are UTC.\n"
    );
    for (title, lines) in parts {
        text += &format!("\n== {title}\n\n{}\n", lines.join("\n"));
    }
    let name = save(&text).map_err(|error| {
        let folder = std::env::current_dir().unwrap_or_default();
        format!(
            "cannot write the report in {}: {error}",
            shown::path(&folder)
        )
    })?;
    print(&format!(
        "The report is in {name}, in this folder. Nothing was sent. Read it before you send it to \
        somebody.\n"
    ))
}

/// Never over another file.
fn save(text: &str) -> io::Result<String> {
    let now = Timestamp::now().strftime("%Y-%m-%d-%H%M%S");
    let mut number = 1;
    loop {
        let more = if number == 1 {
            String::new()
        } else {
            format!("-{number}")
        };
        let name = format!("bark-report-{now}{more}.txt");
        let mut options = File::options();
        match options.write(true).create_new(true).mode(0o600).open(&name) {
            Ok(mut file) => return file.write_all(text.as_bytes()).map(|()| name),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}

type Lines = Vec<String>;

/// Its version, how it stands and what became of the messages. A node that does not answer once is not
/// asked again.
fn ask(names: &mut Names) -> (String, Lines, Lines) {
    let node = match ask_if_running(&Request::Version) {
        Ok(Some(Reply::Version(its))) => own_version_or_hidden(&its),
        Ok(Some(_)) => "does not say, so it is an older one".into(),
        Ok(None) => {
            return (
                String::new(),
                vec!["The node is not running.".into()],
                Lines::new(),
            );
        }
        Err(why) => {
            return (
                String::new(),
                vec![names.text(&why.to_string())],
                Lines::new(),
            );
        }
    };
    let mut own = None;
    let status = match ask_if_running(&Request::Status) {
        Ok(Some(Reply::Status(status))) => {
            own = Some(status.machine);
            now(&status, &unwoken(), names)
        }
        other => vec![odd(other, names)],
    };
    let request = Request::Log {
        id: None,
        at_most: MESSAGES,
    };
    let log = match (ask_if_running(&request), own) {
        (Ok(Some(Reply::Log(tracks))), Some(_)) => {
            // In this order, so that the numbers of the messages go up.
            for track in &tracks {
                names.message(track.id);
            }
            tracks.iter().flat_map(|track| past(track, names)).collect()
        }
        (Ok(Some(Reply::Log(_))), None) => Lines::new(),
        (other, _) => vec![odd(other, names)],
    };
    (node, status, log)
}

fn odd(reply: Result<Option<Reply>, Box<dyn std::error::Error>>, names: &mut Names) -> String {
    match reply {
        Ok(Some(Reply::Failed(why))) if why.starts_with(NOT_KNOWN) => {
            "The node does not know this question, so it is an older one.".into()
        }
        Ok(Some(Reply::Failed(why))) => names.text(&why),
        Ok(Some(_)) => "The node gave an answer to another question.".into(),
        Ok(None) => "The node has stopped.".into(),
        Err(why) => names.text(&why.to_string()),
    }
}

/// Of bark and of each extension next to it, and for each extension a part with what it says about its agent
/// program. Their titles are the names of the files as far as bark knows their words, never a word of the
/// extension.
fn versions(node: &str, names: &mut Names) -> (Lines, Vec<(String, Lines)>) {
    let mut lines = vec![format!("bark: {}", own_version_or_hidden(&VERSION))];
    if !node.is_empty() {
        lines.push(format!("Node: {node}"));
    }
    let mut parts = Vec::new();
    let extensions = extension::all();
    if extensions.is_empty() {
        lines.push("Extensions: none next to bark".into());
    }
    for name in extensions {
        // Not the name as it is: somebody chose it.
        let file = private::extension(&name);
        match extension::version(&name) {
            Ok(version) => {
                lines.push(format!("{file}: {version}"));
                let state = extension::state(&name, names);
                lines.push(format!("{file}, agent program: {}", state.agent));
                if !state.lines.is_empty() {
                    parts.push((file, state.lines));
                }
            }
            Err(why) => lines.push(format!("{file}: {why}")),
        }
    }
    let system = uname();
    let release = private::release(&system.release().to_string_lossy());
    let (system, machine) = (std::env::consts::OS, std::env::consts::ARCH);
    lines.push(format!("System: {system} {release}, {machine}"));
    (lines, parts)
}

fn settings(folders: &Folders, names: &mut Names) -> Lines {
    let config = match Config::load(&folders.config.join("config.toml")) {
        Ok(config) => config,
        Err(error) => return vec![names.text(&error.to_string())],
    };
    let listen = config.listen.map(|at| format!("set, port {}", at.port()));
    vec![
        format!("listen: {}", listen.unwrap_or_else(|| "not set".into())),
        format!("message_ttl: {} s", config.message_ttl.as_secs()),
        format!("message_max_bytes: {}", config.message_max_bytes),
        format!("mailbox_max_messages: {}", config.mailbox_max_messages),
        format!("forward_hops_max: {}", config.forward_hops_max),
        format!("files_max_bytes: {}", config.files_max_bytes),
        format!("files_from_a_machine: {}", config.files_from_a_machine),
        format!("files_leave_free: {}", config.files_leave_free),
        format!("files_kept: {} s", config.files_kept.as_secs()),
    ]
}

fn now(status: &Status, unwoken: &[SessionName], names: &mut Names) -> Lines {
    // First, so that it is the first machine.
    let own = names.machine(status.machine);
    let mut lines = vec![format!("This machine: {own}")];
    lines.extend(match &status.link {
        None => None,
        Some(LinkState::Off) => Some("Link: off".into()),
        Some(LinkState::Open(at)) => Some(format!("Link: open at {}", names.text(&at.to_string()))),
        Some(LinkState::Closed(why)) => Some(format!("Link: NOT open: {}", names.text(why))),
    });
    if let Some(Err(why)) = &status.log {
        lines.push(format!("The node has no log: {}", names.text(why)));
    }
    lines.extend(status.history.as_ref().map(|it| history(it, names)));
    lines.push(title("Machines", status.machines.len()));
    for machine in &status.machines {
        let name = names.machine(machine.key);
        let state = match (machine.is_connected, &machine.why) {
            (true, _) => "connected".into(),
            (false, None) => "not connected".into(),
            (false, Some(why)) => format!("not connected ({})", names.text(why)),
        };
        lines.push(format!("  {name}: {state}"));
    }
    lines.push(title("Sessions", status.mailboxes.len()));
    for (load, presence) in &status.mailboxes {
        let name = names.session(&load.name, status.machine);
        let presence = match presence {
            Presence::Away => "away",
            Presence::Running if unwoken.contains(&load.name) => "running, nothing wakes it",
            Presence::Running => "running",
            Presence::Listening => "listening",
        };
        let (unread, waiting) = (load.unread, load.waiting);
        lines.push(format!(
            "  {name}: {presence}, {unread} unread, {waiting} waiting"
        ));
    }
    lines.push(title("Queued", status.queues.len()));
    for queue in &status.queues {
        let name = names.session(&queue.to, queue.to_machine);
        let why = queue
            .held_back
            .map(|why| format!(", {}", refused(Some(why.into()))));
        let (messages, since) = (queue.messages, time(queue.since));
        let why = why.unwrap_or_default();
        lines.push(format!("  {name}: {messages} messages, since {since}{why}"));
    }
    lines
}

fn title(what: &str, number: usize) -> String {
    format!("{what}:{}", if number == 0 { " none" } else { "" })
}

fn history(history: &History, names: &mut Names) -> String {
    let state = match &history.checked {
        None => "not checked".into(),
        Some((_, None)) => "whole".into(),
        Some((_, Some(broken))) => format!("BROKEN: {}", names.text(&broken.to_string())),
    };
    format!("History: {} steps, {state}", history.steps)
}

fn past(track: &Track, names: &mut Names) -> Lines {
    let session = |names: &mut Names, name, machine: MachineKey| names.session(name, machine);
    let id = names.message(track.id);
    let from = session(names, &track.from, track.from_machine);
    let to = session(names, &track.to, track.to_machine);
    let answers = track
        .in_reply_to
        .map(|it| format!(", answers {}", names.message(it)));
    let answers = answers.unwrap_or_default();
    let mut lines = vec![format!(
        "{id}: {from} to {to}, {} bytes{answers}",
        track.bytes
    )];
    for (at, step) in &track.steps {
        lines.push(format!("  {}  {}", time(*at), taken(*step)));
    }
    if let Some(why) = track.behind {
        let why = refused(Some(why.into()));
        lines.push(format!("  waits for the one before it: {why}"));
    }
    lines
}

fn taken(step: Step) -> String {
    match step {
        Step::Queued => "queued".into(),
        Step::HeldBack(why) => format!("held back: {}", refused(Some(why.into()))),
        Step::Delivered => "delivered".into(),
        Step::Arrived => "arrived".into(),
        Step::Listed => "listed".into(),
        Step::Acked => "acknowledged".into(),
        Step::Expired => "expired".into(),
        Step::Refused(why) => format!("refused: {}", refused(why)),
    }
}

fn end(folders: &Folders, names: &mut Names) -> Lines {
    let text = match last(&folders.log()) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return vec!["There is none.".into()],
        Err(error) => return vec![names.text(&error.to_string())],
    };
    if text.is_empty() {
        return vec!["It is empty.".into()];
    }
    let lines: Vec<_> = text.lines().collect();
    let skipped = lines.len().saturating_sub(LINES);
    lines[skipped..]
        .iter()
        .map(|line| logged(line, names))
        .collect()
}

fn last(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(END)))?;
    let mut text = Vec::new();
    file.take(END).read_to_end(&mut text)?;
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// The words of a crash have no time.
fn logged(line: &str, names: &mut Names) -> String {
    let at = line
        .match_indices(' ')
        .nth(1)
        .map(|(at, _)| line.split_at(at));
    let time = at.and_then(|(time, text)| {
        let time = Timestamp::strptime("%Y-%m-%d %H:%M:%S%:z", time).ok()?;
        Some((time, text))
    });
    match time {
        Some((time, text)) => format!("{time} {}", names.text(text)),
        None => names.text(line),
    }
}

fn time(at: i64) -> String {
    let at = Timestamp::from_millisecond(at).unwrap_or_default();
    format!("{at:.3}")
}
