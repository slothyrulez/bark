//! What the node and its clients say to each other. After an update, sessions with the old tools ask a new
//! node, and new ones an old node. So what exists keeps its form. Something new may only be added in a way
//! that the other side can refuse or leave out.

use std::fmt::Debug;
use std::net::SocketAddr;

use bark_node::{
    Acked, Break, Broadcast, Change, Checked, Elsewhere, End, History, LinkState, Load, Machine,
    MachineKey, MachineName, Message, MessageId, Missed, Notice, Notices, Outcome, Page,
    PairingCode, PairingNews, Presence, Process, Queue, Reason, Refusal, Renamed, Reply, Request,
    Sent, SessionAddress, SessionName, Status, Step, Text, Track, Unread, Waiting,
};
use bark_proto::{Draft, SigningKey};
use bark_store::Why;
use serde::Serialize;
use serde::de::DeserializeOwned;

fn id(number: u8) -> MessageId {
    format!("00000000-0000-4000-8000-0000000000{number:02x}")
        .parse()
        .unwrap()
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn label() -> MachineName {
    "nook".parse().unwrap()
}

fn key() -> MachineKey {
    SigningKey::from_bytes(&[1; 32]).machine_key()
}

fn address() -> SocketAddr {
    "192.0.2.7:7710".parse().unwrap()
}

fn text() -> Text {
    "Ready?".into()
}

const PROCESS: Process = Process {
    pid: 42,
    started: 1234,
};

/// With every field that can be left out.
fn full() -> Message {
    let draft = |number, text| Draft {
        id: id(number),
        from: name("web"),
        to: name("api"),
        to_machine: key(),
        in_reply_to: Some(id(9)),
        depth: 3,
        broadcast: Some(Broadcast::Quiet),
        no_hurry: true,
        sent_at_ms: 1_700_000_000_000,
        content_type: Some("application/json".parse().unwrap()),
        text,
    };
    let machine = SigningKey::from_bytes(&[1; 32]);
    let held = machine.sign(draft(1, text())).into_message();
    machine.forward(draft(2, text()), held).into_message()
}

fn requests() -> Vec<Request> {
    let to: SessionAddress = "api@nook".parse().unwrap();
    let all = vec![
        Request::Enter {
            folder: "/home/me".into(),
            before: None,
            conversation: None,
            window: None,
        },
        Request::Enter {
            folder: "/home/me".into(),
            before: Some(name("web")),
            conversation: Some("c1".into()),
            window: Some(PROCESS),
        },
        Request::Send {
            to: vec![("api".parse().unwrap(), id(1))],
            text: text(),
            content_type: None,
            in_reply_to: None,
            forward: None,
            no_hurry: false,
        },
        Request::Send {
            to: vec![(to, id(1))],
            text: text(),
            content_type: Some("application/json".parse().unwrap()),
            in_reply_to: Some(id(2)),
            forward: Some(id(3)),
            no_hurry: true,
        },
        Request::ToAll {
            id: id(1),
            text: text(),
            content_type: None,
        },
        Request::Broadcast {
            id: id(1),
            text: text(),
            content_type: None,
        },
        Request::Who,
        Request::Elsewhere,
        Request::Inbox { after: 7 },
        Request::Ack(vec![id(1), id(2)]),
        Request::Rename(name("api")),
        Request::Wait {
            session: 42,
            conversation: None,
            says_heard: false,
        },
        Request::Wait {
            session: 42,
            conversation: Some("c1".into()),
            says_heard: true,
        },
        Request::Heard,
        Request::Unread { session: 42 },
        Request::Titled {
            session: 42,
            title: "Web".into(),
        },
        Request::IsBack,
        Request::Status,
        Request::Processes,
        Request::Version,
        Request::Log {
            id: Some(id(1)),
            at_most: 20,
        },
        Request::Check,
        Request::Test(name("api")),
        Request::Invite(label()),
        Request::Invited,
        Request::Join {
            code: PairingCode::new("code".into()),
            label: label(),
        },
        Request::Unpair(label()),
    ];
    // A new one belongs in the list above too.
    for request in &all {
        match request {
            Request::Enter { .. }
            | Request::Send { .. }
            | Request::ToAll { .. }
            | Request::Broadcast { .. }
            | Request::Who
            | Request::Elsewhere
            | Request::Inbox { .. }
            | Request::Ack(_)
            | Request::Rename(_)
            | Request::Wait { .. }
            | Request::Heard
            | Request::Unread { .. }
            | Request::Titled { .. }
            | Request::IsBack
            | Request::Status
            | Request::Processes
            | Request::Version
            | Request::Log { .. }
            | Request::Check
            | Request::Test(_)
            | Request::Invite(_)
            | Request::Invited
            | Request::Join { .. }
            | Request::Unpair(_) => {}
        }
    }
    all
}

fn track() -> Track {
    let steps = [
        Step::Queued,
        Step::HeldBack(Refusal::MailboxFull),
        Step::Delivered,
        Step::Arrived,
        Step::Listed,
        Step::Acked,
        Step::Expired,
        Step::Refused(None),
        Step::Refused(Some(Reason::Unpaired)),
        Step::Refused(Some(Refusal::TooDeep.into())),
    ];
    Track {
        id: id(1),
        from: name("web"),
        from_machine: key(),
        to: name("api"),
        to_machine: key(),
        bytes: 6,
        steps: (1..).zip(steps).collect(),
        behind: Some(Refusal::MailboxFull),
        from_mailbox: Some(1),
        to_mailbox: Some(2),
        in_reply_to: Some(id(2)),
    }
}

fn status() -> Status {
    let load = |number: Option<i64>| Load {
        name: name("web"),
        unread: 1,
        waiting: 2,
        mailbox: number,
        conversation: number.map(|_| "c1".into()),
    };
    let machine = |since: Option<i64>| Machine {
        label: label(),
        key: key(),
        address: address(),
        is_connected: false,
        why: since.map(|_| "timed out".into()),
        since,
    };
    Status {
        machine: key(),
        mailboxes: vec![
            (load(Some(1)), Presence::Listening),
            (load(None), Presence::Running),
            (load(None), Presence::Away),
        ],
        queues: vec![Queue {
            to: name("api"),
            to_machine: key(),
            messages: 1,
            since: 5,
            held_back: Some(Refusal::MailboxFull),
        }],
        log: Some(Ok("/node.log".into())),
        history: Some(History {
            steps: 3,
            since: Some(5),
            checked: Some((6, None)),
        }),
        machines: vec![machine(Some(5)), machine(None)],
        link: Some(LinkState::Open(address())),
    }
}

fn inbox() -> Reply {
    let plain = Message {
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        content_type: None,
        forward: None,
        ..full()
    };
    let waiting = |position, message| Waiting {
        position,
        message,
        seen: position == 1,
    };
    let notice = |end, reason| Notice {
        id: id(1),
        to: name("api"),
        to_machine: key(),
        end,
        reason,
        delivered: true,
    };
    let news = |change| PairingNews {
        change,
        label: label(),
        machine: key(),
        at: 5,
    };
    Reply::Inbox {
        machine: key(),
        page: Page {
            messages: vec![waiting(1, plain), waiting(2, full())],
            more: 1,
        },
        notices: Notices {
            notices: vec![
                notice(End::Refused, Some(Reason::Unpaired)),
                notice(End::Expired, Some(Refusal::UnknownRecipient.into())),
                notice(End::Acked, None),
            ],
            more: 1,
        },
        pairings: [Change::Paired, Change::Again, Change::Unpaired]
            .map(news)
            .into(),
        labels: vec![(key(), label())],
        newer: Vec::new(),
    }
}

fn replies() -> Vec<Reply> {
    let outcome = |state, reason| Outcome {
        id: id(1),
        state,
        reason,
    };
    let checked = |why| {
        Reply::Checked(Checked {
            steps: 3,
            since: Some(5),
            broken: Some(Break { position: 2, why }),
        })
    };
    let refusals = [
        Refusal::MailboxFull,
        Refusal::UnknownRecipient,
        Refusal::TooLarge,
        Refusal::BadSignature,
        Refusal::TooDeep,
        Refusal::NotTheirs,
    ];
    let mut outcomes = vec![
        outcome(Sent::Queued, None),
        outcome(Sent::Delivered, None),
        outcome(Sent::Acked, None),
        outcome(Sent::Expired, None),
        outcome(Sent::Refused, Some(Reason::Unpaired)),
    ];
    outcomes.extend(refusals.map(|it| outcome(Sent::Refused, Some(it.into()))));
    let missed = [
        Missed::NotConnected,
        Missed::Silent,
        Missed::NoSession,
        Missed::TooMany,
        Missed::JustConnected,
        Missed::Unknown,
    ];
    let sessions = Elsewhere::Sessions {
        sessions: vec![(name("api"), Presence::Listening)],
        more: 1,
    };
    let all = vec![
        Reply::Entered(name("web")),
        Reply::WentOn(name("web")),
        Reply::Who {
            name: name("web"),
            others: vec![(name("api"), Presence::Away)],
        },
        Reply::Elsewhere(vec![
            (label(), Elsewhere::NotConnected),
            (label(), Elsewhere::Silent),
            (label(), sessions),
        ]),
        Reply::Sent {
            outcomes,
            answered: Some(Acked::Now),
            too_deep: true,
        },
        Reply::Sent {
            outcomes: Vec::new(),
            answered: None,
            too_deep: false,
        },
        Reply::ToAll {
            copies: vec![("api@nook".parse().unwrap(), outcome(Sent::Queued, None))],
            missed: missed.map(|it| (label(), it)).into(),
        },
        Reply::Broadcast(vec![(name("api"), outcome(Sent::Delivered, None))]),
        inbox(),
        Reply::Inbox {
            machine: key(),
            page: Page::default(),
            notices: Notices::default(),
            pairings: Vec::new(),
            labels: Vec::new(),
            newer: Vec::new(),
        },
        Reply::Acked(vec![Acked::Now, Acked::Before, Acked::Unknown]),
        Reply::Renamed(Renamed::Done),
        Reply::Renamed(Renamed::Taken),
        Reply::Renamed(Renamed::Unknown),
        Reply::Titled(Some(name("web"))),
        Reply::IsBack(true),
        Reply::Unread(Unread::default()),
        Reply::Unread(Unread {
            from: vec![("api@nook".into(), 2)],
            notices: 1,
            listed: 1,
            pairings: vec![(Change::Paired, label())],
            went_on: true,
        }),
        Reply::Replaced,
        Reply::Noted,
        Reply::Test,
        Reply::Status(status()),
        Reply::Status(Status {
            mailboxes: Vec::new(),
            queues: Vec::new(),
            log: Some(Err("no space".into())),
            history: None,
            machines: Vec::new(),
            link: Some(LinkState::Closed("in use".into())),
            ..status()
        }),
        Reply::Status(Status {
            mailboxes: Vec::new(),
            queues: Vec::new(),
            log: None,
            history: Some(History {
                steps: 3,
                since: None,
                checked: Some((
                    6,
                    Some(Break {
                        position: 2,
                        why: Why::Changed,
                    }),
                )),
            }),
            machines: Vec::new(),
            link: Some(LinkState::Off),
            ..status()
        }),
        Reply::Processes(vec![(name("web"), PROCESS)]),
        Reply::Version("0.2.0".into()),
        Reply::Log(vec![
            track(),
            Track {
                steps: Vec::new(),
                behind: None,
                from_mailbox: None,
                to_mailbox: None,
                in_reply_to: None,
                ..track()
            },
        ]),
        checked(Why::Changed),
        checked(Why::Missing),
        checked(Why::Extra),
        checked(Why::Last),
        Reply::Invited(PairingCode::new("code".into())),
        Reply::NotYet("wrong code".into()),
        Reply::Paired {
            label: label(),
            key: key(),
            is_confirmed: true,
        },
        Reply::Unpaired,
        Reply::Rejected("no".into()),
        Reply::Failed("disk".into()),
    ];
    // A new one belongs in the list above too.
    for reply in &all {
        match reply {
            Reply::Entered(_)
            | Reply::WentOn(_)
            | Reply::Who { .. }
            | Reply::Elsewhere(_)
            | Reply::Sent { .. }
            | Reply::ToAll { .. }
            | Reply::Broadcast(_)
            | Reply::Inbox { .. }
            | Reply::Acked(_)
            | Reply::Renamed(_)
            | Reply::Titled(_)
            | Reply::IsBack(_)
            | Reply::Unread(_)
            | Reply::Replaced
            | Reply::Noted
            | Reply::Test
            | Reply::Status(_)
            | Reply::Processes(_)
            | Reply::Version(_)
            | Reply::Log(_)
            | Reply::Checked(_)
            | Reply::Invited(_)
            | Reply::NotYet(_)
            | Reply::Paired { .. }
            | Reply::Unpaired
            | Reply::Rejected(_)
            | Reply::Failed(_) => {}
        }
    }
    all
}

/// One line for each, as it goes through the socket.
fn lines<T: Serialize + DeserializeOwned + PartialEq + Debug>(all: Vec<T>) -> String {
    let line = |it: &T| {
        let line = serde_json::to_string(it).unwrap();
        assert_eq!(&serde_json::from_str::<T>(&line).unwrap(), it, "{line}");
        // How a key is written is tested with the keys. Next to the word "key" it looks like a secret.
        line.replace(&key().to_string(), "(machine)")
    };
    all.iter().map(line).collect::<Vec<_>>().join("\n")
}

#[test]
fn what_a_client_asks_keeps_its_form() {
    insta::assert_snapshot!(lines(requests()));
}

#[test]
fn what_the_node_answers_keeps_its_form() {
    insta::assert_snapshot!(lines(replies()));
}
