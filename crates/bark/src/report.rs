//! `bark status` and `bark log`, for the user: why did a message not arrive? They never show a text
//! and never start the node.

use std::io::{self, Write as _};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use bark_node::{
    Client, ClientError, Folders, History, LinkState, Load, Machine, MachineKey, MessageId,
    NOT_KNOWN, Presence, Queue, Reply, Request, SessionName, Status, Step, Track, VERSION, ago,
    shown, unexpected,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use tokio::time::timeout;

use crate::agents;
use crate::words::refused;

/// How long to wait for the node.
const PATIENCE: Duration = Duration::from_secs(5);

pub type Done = Result<ExitCode, Box<dyn std::error::Error>>;

pub fn status() -> Done {
    match ask(&Request::Status)? {
        Reply::Status(status) => {
            let node = node();
            let mut ended = Vec::new();
            if status.mailboxes.iter().any(|(_, is)| *is == Presence::Away)
                // An older node does not know the question.
                && let Ok(Some(Reply::Ended { sessions, .. })) =
                    ask_if_running(&Request::Ended(Vec::new()))
            {
                ended = sessions;
            }
            print(&(node + &now(&status, &ended, &unwoken()) + &crate::setup::missing()))
        }
        other => Err(unexpected(other).into()),
    }
}

/// The sessions that nothing wakes. None from a node that is too old to say it, or does not answer.
pub fn unwoken() -> Vec<SessionName> {
    match ask_if_running(&Request::Unwoken) {
        Ok(Some(Reply::Unwoken(all))) => all.into_iter().map(|(name, _)| name).collect(),
        _ => Vec::new(),
    }
}

/// `None` from a node that is too old to say it, or does not answer.
pub fn version() -> Option<String> {
    match ask_if_running(&Request::Version) {
        Ok(Some(Reply::Version(version))) => Some(version),
        _ => None,
    }
}

/// After an update the old node runs on. Empty if the node does not answer: `bark status` has just heard
/// from it, so it ended or is busy.
fn node() -> String {
    let node = match ask_if_running(&Request::Version) {
        Ok(Some(Reply::Version(version))) if version == *VERSION => {
            return format!("Node: bark {version}\n");
        }
        Ok(Some(Reply::Version(version))) => format!("bark {version}"),
        Ok(Some(Reply::Failed(why))) if why.starts_with(NOT_KNOWN) => "an older bark".into(),
        _ => return String::new(),
    };
    format!(
        "Node: {node}, and this command is bark {}. `bark restart` starts this one.\n",
        *VERSION
    )
}

pub fn peers() -> Done {
    match ask(&Request::Status)? {
        Reply::Status(status) => print(&(machines(&status).join("\n") + "\n")),
        other => Err(unexpected(other).into()),
    }
}

pub fn log(id: Option<MessageId>, last: u16) -> Done {
    let at_most = last.into();
    let request = Request::Log { id, at_most };
    let tracks = match ask(&request)? {
        Reply::Log(tracks) => tracks,
        other => return Err(unexpected(other).into()),
    };
    match (tracks.as_slice(), id) {
        ([], Some(id)) => print(&format!(
            "There is no message {id}, or it ended long ago.\n"
        )),
        ([], None) => print("There are no messages.\n"),
        (tracks, _) => {
            // Without it, machines are named by their keys.
            let status = match ask(&Request::Status) {
                Ok(Reply::Status(status)) => Some(status),
                _ => None,
            };
            let past = |track| past(track, status.as_ref());
            print(&tracks.iter().map(past).collect::<String>())
        }
    }
}

pub fn check() -> Done {
    let checked = match ask(&Request::Check)? {
        Reply::Checked(checked) => checked,
        other => return Err(unexpected(other).into()),
    };
    let steps = steps(checked.steps, checked.since);
    let Some(broken) = checked.broken else {
        return print(&format!("The history is whole. It has {steps}.\n"));
    };
    let said = format!("The history is BROKEN: {broken}.\nIt has {steps}. ");
    let printed = print(&(said + "Bark goes on, and repairs nothing.\n"));
    printed.map(|_| ExitCode::FAILURE)
}

/// How long a hook may need to say that it has heard a test.
const HEARD: Duration = Duration::from_secs(3);

pub fn test(name: &SessionName) -> Done {
    // First, because a node that is too old, busy or gone says something else.
    match ask(&Request::Version)? {
        Reply::Version(_) => {}
        Reply::Failed(why) if why.starts_with(NOT_KNOWN) => return Err(TOO_OLD.into()),
        other => return Err(unexpected(other).into()),
    }
    match wake(name)? {
        Some(Reply::Noted) => print(&format!(
            "{name} heard the test. It should say so in its own terminal now.\n"
        )),
        Some(Reply::Rejected(why)) => Err(why.into()),
        Some(Reply::Failed(why)) if why.starts_with(NOT_KNOWN) => Err(TOO_OLD.into()),
        Some(other) => Err(unexpected(other).into()),
        None => Err(format!(
            "nobody said in time that {name} heard the test. This computer or its disk may be busy: try \
            again. If you see this each time, and {name} says nothing about a test either, {name} may be \
            from an older bark: start it again"
        )
        .into()),
    }
}

const TOO_OLD: &str = "the node is an older bark, which knows no test. `bark restart` starts the \
    new one";

/// `None` if its hook has not said in time that it has heard it, or is gone, or if the node is slow.
#[tokio::main(flavor = "current_thread")]
async fn wake(name: &SessionName) -> Result<Option<Reply>, Box<dyn std::error::Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let mut node = Client::connect(&folders).await?;
    match timeout(HEARD, node.ask(&Request::Test(name.clone()))).await {
        Err(_) | Ok(Err(ClientError::Lost(_))) => Ok(None),
        Ok(reply) => Ok(Some(reply?)),
    }
}

pub fn ask(request: &Request) -> Result<Reply, Box<dyn std::error::Error>> {
    if let Some(reply) = ask_if_running(request)? {
        return Ok(reply);
    }
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let log = Some(folders.log()).filter(|log| log.exists());
    let log = log.map(|log| format!(" The log of the last one: {}", shown::path(&log)));
    Err(format!(
        "the node is not running. A session starts it when it needs it, and so does \
        `bark node`.{}",
        log.unwrap_or_default()
    )
    .into())
}

/// `None` if no node runs.
#[tokio::main(flavor = "current_thread")]
pub async fn ask_if_running(
    request: &Request,
) -> Result<Option<Reply>, Box<dyn std::error::Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let mut node = match Client::connect(&folders).await {
        Err(ClientError::NotRunning) => return Ok(None),
        node => node?,
    };
    match timeout(PATIENCE, node.ask(request)).await {
        Ok(reply) => Ok(Some(reply?)),
        Err(_) => Err(match request {
            Request::Unpair(_) => unsure(PATIENCE),
            _ => slow(PATIENCE),
        }
        .into()),
    }
}

/// The node did not answer after so long, and nothing was asked that matters when it comes late. Something holds
/// its socket, so it runs. Nothing tells from here whether it is only slow, or hangs: a restart would mostly end a
/// node that works.
pub fn slow(waited: Duration) -> String {
    format!("{} Try again", busy(waited))
}

/// The same for what the node may still do, although nobody waits for its answer any more.
pub fn unsure(waited: Duration) -> String {
    format!(
        "{} The node may still do what you asked: `bark peers` shows whether it did",
        busy(waited)
    )
}

fn busy(waited: Duration) -> String {
    format!(
        "the node did not answer in {} seconds. It runs, so this computer or its disk may be busy.",
        waited.as_secs()
    )
}

/// Whoever reads it may stop early, as `head` does.
pub fn print(text: &str) -> Done {
    match io::stdout().write_all(text.as_bytes()) {
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error.into()),
        _ => Ok(ExitCode::SUCCESS),
    }
}

/// `None` from an older node.
pub fn link(status: &Status) -> Option<String> {
    Some(match status.link.as_ref()? {
        LinkState::Off => "Link: off, because `listen` is not configured".into(),
        LinkState::Open(at) => format!("Link: open at {at}"),
        LinkState::Closed(why) => format!("Link: NOT open: {why}"),
    })
}

fn now(status: &Status, ended: &[SessionName], unwoken: &[SessionName]) -> String {
    let own = &status.machine;
    let mut lines = vec![format!("Machine: {own}")];
    lines.extend(link(status));
    lines.extend(machines(status));
    match &status.log {
        Some(Ok(path)) => lines.push(format!("Log of the node: {}", shown::path(Path::new(path)))),
        // It names the file, and may be from an older node, which does not write anything out.
        Some(Err(why)) => lines.push(format!(
            "The node has no log: {}",
            shown::visible(why, true)
        )),
        None => {}
    }
    lines.extend(status.history.as_ref().map(history));
    lines.push(String::new());
    match status.mailboxes.as_slice() {
        [] => lines.push("Mailboxes: none".into()),
        mailboxes => {
            lines.push("Mailboxes:".into());
            lines.extend(mailboxes.iter().map(|it| mailbox(it, ended, unwoken)));
        }
    }
    lines.push(String::new());
    match status.queues.as_slice() {
        [] => lines.push("Queued: nothing".into()),
        queues => {
            lines.push("Queued:".into());
            lines.extend(queues.iter().map(|queue| queued(queue, status)));
        }
    }
    lines.join("\n") + "\n"
}

/// A pairing that the user may not know of yet stands out for so long, in milliseconds.
const NEW: i64 = 24 * 60 * 60 * 1000;

fn machines(status: &Status) -> Vec<String> {
    if status.machines.is_empty() {
        return vec!["Paired machines: none".into()];
    }
    let machine = |machine: &Machine| {
        let is_connected = match (machine.is_connected, &machine.why) {
            (true, _) => "connected".into(),
            (false, None) => "not connected".into(),
            (false, Some(why)) => format!("not connected ({why})"),
        };
        let Machine { label, address, .. } = machine;
        let since = machine.since.map(|since| {
            let new = Timestamp::now().as_millisecond() - since < NEW;
            format!(
                ", paired since {}{}",
                time(since),
                if new { ", NEW" } else { "" }
            )
        });
        let since = since.unwrap_or_default();
        format!(
            "  {label}: {is_connected}, at {address}, {}{since}",
            machine.key
        )
    };
    let machines = status.machines.iter().map(machine);
    let mut lines = vec!["Paired machines:".into()];
    lines.extend(machines);
    if status.machines.iter().any(|machine| !machine.is_connected) {
        lines.push(SILENT.into());
    }
    lines
}

/// A machine that ended the pairing does not say so: it only lets this one in no more.
const SILENT: &str = "  A machine that is not connected may be off or out of reach, or may have ended \
    the pairing on its side: it is silent in both cases.";

fn history(history: &History) -> String {
    let steps = steps(history.steps, history.since);
    let checked = match &history.checked {
        None => "but it could not be checked".into(),
        Some((at, broken)) => {
            let when = ago(u64::try_from(*at).unwrap_or(0));
            match broken {
                None => format!("whole when checked {when}"),
                Some(broken) => format!("BROKEN when checked {when}: {broken}"),
            }
        }
    };
    format!("History: {steps}, {checked}")
}

fn steps(steps: usize, since: Option<i64>) -> String {
    match (steps, since) {
        (1, Some(since)) => format!("1 step since {}", time(since)),
        (_, Some(since)) => format!("{steps} steps since {}", time(since)),
        (_, None) => "no steps yet".into(),
    }
}

fn mailbox(
    (load, presence): &(Load, Presence),
    ended: &[SessionName],
    unwoken: &[SessionName],
) -> String {
    let presence = match presence {
        Presence::Away if ended.contains(&load.name) => "closed",
        Presence::Away => "not connected",
        Presence::Running if unwoken.contains(&load.name) => "running, nothing wakes it",
        Presence::Running => "running",
        Presence::Listening => "a message wakes it",
    };
    let Load {
        name,
        unread,
        waiting,
        agent,
        ..
    } = load;
    // Which agent program its last session was, if that said so.
    let agent = agent
        .as_ref()
        .map(|agent| format!(" ({})", agents::name(agent)));
    let agent = agent.unwrap_or_default();
    match waiting {
        0 => format!("  {name}{agent}: {presence}"),
        _ => format!(
            "  {name}{agent}: {presence}, {unread} unread, {waiting} waiting for an acknowledgement"
        ),
    }
}

fn queued(queue: &Queue, status: &Status) -> String {
    let own = Some(status.machine);
    let to = address(&queue.to, &queue.to_machine, own, &status.machines);
    let messages = match queue.messages {
        1 => "1 message".into(),
        number => format!("{number} messages"),
    };
    let since = ago(u64::try_from(queue.since).unwrap_or(0));
    let why = queue.held_back.map(|reason| step(Step::HeldBack(reason)));
    let why = why.map(|why| format!(", {why}")).unwrap_or_default();
    format!("  for {to}: {messages}, since {since}{why}")
}

fn past(track: &Track, status: Option<&Status>) -> String {
    let Track {
        id, bytes, steps, ..
    } = track;
    let own = status.map(|status| status.machine);
    let machines = status.map_or(&[][..], |status| &status.machines);
    let from = address(&track.from, &track.from_machine, own, machines);
    let to = address(&track.to, &track.to_machine, own, machines);
    let mut text = format!("{id}  {from} to {to}, {bytes} bytes\n");
    for (at, what) in steps {
        text += &format!("  {}  {}\n", time(*at), step(*what));
    }
    if let Some(reason) = track.behind {
        let why = step(Step::HeldBack(reason));
        text += &format!("  {:19}  waits for the one before it, {why}\n", "");
    }
    text
}

/// As agents write it, with the label that the user gave a paired machine.
fn address(
    session: &SessionName,
    machine: &MachineKey,
    own: Option<MachineKey>,
    machines: &[Machine],
) -> String {
    let mut paired = machines.iter();
    match paired.find(|paired| paired.key == *machine) {
        _ if Some(*machine) == own => session.to_string(),
        Some(paired) => format!("{session}@{}", paired.label),
        None => format!("{session} on machine {machine}"),
    }
}

fn step(step: Step) -> String {
    match step {
        Step::Queued => "queued".into(),
        Step::HeldBack(reason) => format!("held back: {}", refused(Some(reason.into()))),
        Step::Delivered => "delivered".into(),
        Step::Arrived => "arrived".into(),
        Step::Listed => "listed".into(),
        Step::Acked => "acknowledged".into(),
        Step::Expired => "expired".into(),
        Step::Refused(reason) => format!("refused: {}", refused(reason)),
    }
}

/// In the user's time zone.
fn time(at: i64) -> String {
    match Timestamp::from_millisecond(at) {
        Ok(at) => {
            let local = at.to_zoned_datetime(TimeZone::system());
            local.strftime("%Y-%m-%d %H:%M:%S").to_string()
        }
        Err(_) => format!("{at:<19}"),
    }
}
