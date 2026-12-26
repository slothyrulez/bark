//! `bark status --json` and `bark log --json`, for other programs. They hold no text of a message and
//! never start the node. Fields and words may be added. If one that is there goes away or means
//! something else, `VERSION` goes up.

use bark_node::{
    AgentName, MachineKey, MessageId, Presence, Process, Reason, Reply, Request, SessionName,
    Share, Status, Step, Track, unexpected,
};
use jiff::Timestamp;
use serde::Serialize;

use crate::report::{Done, ask_if_running, print, unwoken, version};

const VERSION: u32 = 1;

/// What is not known is left out.
#[derive(Serialize)]
struct Document<T> {
    version: u32,
    running: bool,
    #[serde(flatten)]
    content: Option<T>,
}

#[derive(Serialize)]
struct Now {
    #[serde(skip_serializing_if = "Option::is_none")]
    node_version: Option<String>,
    /// As it was before the rest was read, so the rest has every step up to it.
    #[serde(skip_serializing_if = "Option::is_none")]
    last_step: Option<i64>,
    mailboxes: Vec<Mailbox>,
    machines: Vec<Machine>,
    queued: Vec<Queued>,
}

#[derive(Serialize)]
struct Mailbox {
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    name: SessionName,
    state: &'static str,
    /// Only with `running`, and only where it is certain.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    nothing_wakes: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<String>,
    /// Which agent program its last session was, in bark's word for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<AgentName>,
    unread: usize,
    waiting: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    process: Option<Process>,
}

#[derive(Serialize)]
struct Machine {
    name: String,
    /// As `bark peers` prints it. It stays when the name changes.
    key: MachineKey,
    connected: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paired_at: Option<String>,
}

#[derive(Serialize)]
struct Queued {
    to: String,
    /// Only of another machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    to_machine: Option<MachineKey>,
    messages: usize,
    since: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    held_back: Option<Reason>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    senders: Vec<Sender>,
}

#[derive(Serialize)]
struct Sender {
    #[serde(skip_serializing_if = "Option::is_none")]
    mailbox: Option<String>,
    name: SessionName,
    messages: usize,
}

#[derive(Serialize)]
struct Past {
    messages: Vec<Message>,
}

#[derive(Serialize)]
struct Message {
    id: MessageId,
    from: String,
    /// Only of another machine, like `to_machine`.
    #[serde(skip_serializing_if = "Option::is_none")]
    from_machine: Option<MachineKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    from_mailbox: Option<String>,
    to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    to_machine: Option<MachineKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to_mailbox: Option<String>,
    bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    in_reply_to: Option<MessageId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    behind: Option<Reason>,
    /// The same in all copies of one message to everybody.
    #[serde(skip_serializing_if = "Option::is_none")]
    broadcast: Option<MessageId>,
    steps: Vec<Taken>,
}

#[derive(Serialize)]
struct Taken {
    at: String,
    step: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<Reason>,
}

pub fn status() -> Done {
    // First: a number that is newer than the rest would hide a step from whoever waits for the next one.
    let last_step = match ask_if_running(&Request::LastStep)? {
        Some(Reply::LastStep(number)) => Some(number),
        // An older node does not know the question.
        _ => None,
    };
    let Some(status) = now()? else {
        return show(None::<Now>);
    };
    let processes = match ask_if_running(&Request::Processes)? {
        Some(Reply::Processes(processes)) => processes,
        // An older node does not know the question.
        _ => Vec::new(),
    };
    show(Some(Now {
        node_version: version(),
        last_step,
        mailboxes: mailboxes(&status, &processes, &unwoken()),
        machines: machines(&status),
        queued: queued(&status),
    }))
}

pub fn log(id: Option<MessageId>, last: u16) -> Done {
    let at_most = last.into();
    let tracks = match ask_if_running(&Request::Log { id, at_most })? {
        None => return show(None::<Past>),
        Some(Reply::Log(tracks)) => tracks,
        Some(other) => return Err(unexpected(other).into()),
    };
    show(now()?.map(|status| {
        Past {
            messages: tracks
                .into_iter()
                .map(|track| message(track, &status))
                .collect(),
        }
    }))
}

fn now() -> Result<Option<Status>, Box<dyn std::error::Error>> {
    match ask_if_running(&Request::Status)? {
        None => Ok(None),
        Some(Reply::Status(status)) => Ok(Some(status)),
        Some(other) => Err(unexpected(other).into()),
    }
}

fn show<T: Serialize>(content: Option<T>) -> Done {
    let document = Document {
        version: VERSION,
        running: content.is_some(),
        content,
    };
    print(&(serde_json::to_string(&document)? + "\n"))
}

fn mailboxes(
    status: &Status,
    processes: &[(SessionName, Process)],
    unwoken: &[SessionName],
) -> Vec<Mailbox> {
    let process = |name| {
        let found = processes.iter().find(|(mailbox, _)| mailbox == name);
        found.map(|(_, process)| *process)
    };
    let mailboxes = status.mailboxes.iter();
    mailboxes
        .map(|(load, presence)| Mailbox {
            id: load.mailbox.map(|id| id.to_string()),
            name: load.name.clone(),
            state: match presence {
                Presence::Away => "away",
                Presence::Running => "running",
                Presence::Listening => "listening",
            },
            nothing_wakes: *presence == Presence::Running && unwoken.contains(&load.name),
            session: load.conversation.clone(),
            agent: load.agent.clone(),
            unread: load.unread,
            waiting: load.waiting,
            process: process(&load.name),
        })
        .collect()
}

fn machines(status: &Status) -> Vec<Machine> {
    let machines = status.machines.iter();
    machines
        .map(|machine| Machine {
            name: machine.label.to_string(),
            key: machine.key,
            connected: machine.is_connected,
            why: machine.why.clone().filter(|_| !machine.is_connected),
            paired_at: machine.since.map(time),
        })
        .collect()
}

fn queued(status: &Status) -> Vec<Queued> {
    let queues = status.queues.iter();
    queues
        .map(|queue| Queued {
            to: address(&queue.to, &queue.to_machine, status),
            to_machine: other(queue.to_machine, status),
            messages: queue.messages,
            since: time(queue.since),
            held_back: queue.held_back.map(Reason::from),
            senders: queue.senders.iter().map(sender).collect(),
        })
        .collect()
}

fn sender(share: &Share) -> Sender {
    Sender {
        mailbox: share.mailbox.map(|id| id.to_string()),
        name: share.name.clone(),
        messages: share.messages,
    }
}

fn message(track: Track, status: &Status) -> Message {
    Message {
        id: track.id,
        from: address(&track.from, &track.from_machine, status),
        from_machine: other(track.from_machine, status),
        from_mailbox: track.from_mailbox.map(|id| id.to_string()),
        to: address(&track.to, &track.to_machine, status),
        to_machine: other(track.to_machine, status),
        to_mailbox: track.to_mailbox.map(|id| id.to_string()),
        bytes: track.bytes,
        in_reply_to: track.in_reply_to,
        behind: track.behind.map(Reason::from),
        broadcast: track.broadcast,
        steps: (track.steps.into_iter())
            .map(|(at, step)| taken(at, step))
            .collect(),
    }
}

fn taken(at: i64, step: Step) -> Taken {
    let (step, reason) = match step {
        Step::Queued => ("queued", None),
        Step::HeldBack(refusal) => ("held_back", Some(refusal.into())),
        Step::Delivered => ("delivered", None),
        Step::Arrived => ("arrived", None),
        Step::Listed => ("listed", None),
        Step::Acked => ("acknowledged", None),
        Step::Expired => ("expired", None),
        Step::Refused(reason) => ("refused", reason),
    };
    Taken {
        at: time(at),
        step,
        reason,
    }
}

/// The key of a machine, unless it is this one.
fn other(machine: MachineKey, status: &Status) -> Option<MachineKey> {
    Some(machine).filter(|it| *it != status.machine)
}

/// `api@laptop`, or `api@` and the key of a machine that is not paired any more.
fn address(session: &SessionName, machine: &MachineKey, status: &Status) -> String {
    let mut paired = status.machines.iter();
    match paired.find(|paired| paired.key == *machine) {
        _ if *machine == status.machine => session.to_string(),
        Some(paired) => format!("{session}@{}", paired.label),
        None => format!("{session}@{machine}"),
    }
}

/// With milliseconds, because much happens within one second.
fn time(at: i64) -> String {
    let at = Timestamp::from_millisecond(at).unwrap_or_default();
    format!("{at:.3}")
}
