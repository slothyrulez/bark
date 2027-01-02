//! What the node and its clients say to each other. After an update, sessions with the old tools ask a new
//! node, and new ones an old node. So what exists keeps its form. Something new may only be added in a way
//! that the other side can refuse or leave out.

use std::fmt::Debug;
use std::net::SocketAddr;

use bark_client::{
    Acked, Break, Broadcast, Change, Checked, Elsewhere, End, FromFolder, History, LeftOut,
    LinkState, Load, Machine, MachineKey, MachineName, Message, MessageId, Missed, Notice, Notices,
    Origin, Outcome, Page, PairingCode, PairingNews, Presence, Process, Queue, Reason, Refusal,
    Renamed, Reply, Request, Sent, SessionAddress, SessionName, Share, Starters, Status, Step,
    Text, Track, Unread, Unwoken, Waiting, Why,
};
use bark_proto::{Draft, MailboxId, SigningKey};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn id(number: u8) -> MessageId {
    format!("00000000-0000-4000-8000-0000000000{number:02x}")
        .parse()
        .unwrap()
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn mailbox() -> MailboxId {
    "01890a5d-ac96-774b-bcce-b302099a8057".parse().unwrap()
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
        from_id: Some(mailbox()),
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
            agent: None,
            shares_parent: false,
            starters: None,
            is_certain: false,
        },
        Request::Enter {
            folder: "/home/me".into(),
            before: Some(name("web")),
            conversation: Some("c1".into()),
            window: Some(PROCESS),
            agent: None,
            shares_parent: false,
            starters: None,
            is_certain: false,
        },
        Request::Enter {
            folder: "/home/me".into(),
            before: Some(name("web")),
            conversation: Some("c1".into()),
            window: Some(PROCESS),
            agent: Some("codex".parse().unwrap()),
            shares_parent: true,
            starters: Some(Starters {
                server: PROCESS,
                of_server: PROCESS,
                of_session: Some(PROCESS),
            }),
            is_certain: true,
        },
        Request::Send {
            to: vec![("api".parse().unwrap(), id(1))],
            text: text(),
            content_type: None,
            in_reply_to: None,
            forward: None,
            no_hurry: false,
            quiet: Vec::new(),
        },
        Request::Send {
            to: vec![(to, id(1))],
            text: text(),
            content_type: Some("application/json".parse().unwrap()),
            in_reply_to: Some(id(2)),
            forward: Some(id(3)),
            no_hurry: true,
            quiet: vec![id(1)],
        },
        Request::SendFiles {
            to: vec![("api".parse().unwrap(), id(1))],
            text: text(),
            content_type: None,
            in_reply_to: Some(id(2)),
            no_hurry: true,
            quiet: Vec::new(),
            files: FromFolder {
                folder: "/home/me".into(),
                is: Some((1, 2)),
                paths: vec!["src/a.rs".into(), "docs".into()],
            },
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
        Request::Mailboxes,
        Request::MailboxesElsewhere,
        Request::NewOwners(vec![(key(), name("web"), mailbox())]),
        Request::Inbox { after: 7 },
        Request::InFull(id(1)),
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
        Request::WaitForMail,
        Request::WaitForNewestMail,
        Request::NothingWakes(Unwoken::NoHook),
        Request::NothingWakes(Unwoken::Extension),
        Request::Agent("codex".parse().unwrap()),
        Request::Conversation("c1".into()),
        Request::Unread {
            session: 42,
            conversation: None,
        },
        Request::Unread {
            session: 42,
            conversation: Some("c1".into()),
        },
        Request::InConversation {
            session: 42,
            conversation: "c1".into(),
        },
        Request::Runs { session: 42 },
        Request::GaveUp { session: 42 },
        Request::Titled {
            session: 42,
            title: "Web".into(),
        },
        Request::Called {
            session: 42,
            conversation: "c1".into(),
            title: "Web".into(),
        },
        Request::IsBack,
        Request::Status,
        Request::Processes,
        Request::Unwoken,
        Request::LastStep,
        Request::Ended(vec![id(1)]),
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
            | Request::SendFiles { .. }
            | Request::ToAll { .. }
            | Request::Broadcast { .. }
            | Request::Who
            | Request::Elsewhere
            | Request::Mailboxes
            | Request::MailboxesElsewhere
            | Request::NewOwners(_)
            | Request::Inbox { .. }
            | Request::InFull(_)
            | Request::Ack(_)
            | Request::Rename(_)
            | Request::Wait { .. }
            | Request::Heard
            | Request::WaitForMail
            | Request::WaitForNewestMail
            | Request::NothingWakes(_)
            | Request::Agent(_)
            | Request::Conversation(_)
            | Request::Unread { .. }
            | Request::InConversation { .. }
            | Request::Runs { .. }
            | Request::GaveUp { .. }
            | Request::Titled { .. }
            | Request::Called { .. }
            | Request::IsBack
            | Request::Status
            | Request::Processes
            | Request::Unwoken
            | Request::LastStep
            | Request::Ended(_)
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
        broadcast: Some(id(3)),
    }
}

fn status() -> Status {
    let load = |number: Option<i64>| Load {
        name: name("web"),
        unread: 1,
        waiting: 2,
        mailbox: number,
        conversation: number.map(|_| "c1".into()),
        agent: number.map(|_| "codex".parse().unwrap()),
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
            senders: vec![
                Share {
                    mailbox: Some(1),
                    name: name("web"),
                    messages: 1,
                },
                Share {
                    mailbox: None,
                    name: name("old"),
                    messages: 1,
                },
            ],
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
        given: position == 1,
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
            broken: Some(Break {
                position: 2,
                why,
                message: None,
            }),
        })
    };
    let refusals = [
        Refusal::MailboxFull,
        Refusal::UnknownRecipient,
        Refusal::TooLarge,
        Refusal::BadSignature,
        Refusal::TooDeep,
        Refusal::NotTheirs,
        Refusal::OneAtATime,
        Refusal::NoRoom,
        Refusal::FilesTooLarge,
        Refusal::FilesChanged,
        Refusal::BadFiles,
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
    let mailboxes = Elsewhere::Mailboxes {
        mailboxes: vec![(name("api"), Presence::Listening, mailbox())],
        more: 1,
    };
    let all = vec![
        Reply::Mailboxes {
            own: (name("web"), mailbox()),
            others: vec![(name("api"), Presence::Away, mailbox())],
            origins: vec![
                (
                    name("api"),
                    Origin {
                        folder: "/src/api".into(),
                        came_at: Some(1_800_000_000_000),
                    },
                ),
                (
                    name("docs"),
                    Origin {
                        folder: "/src/docs".into(),
                        came_at: None,
                    },
                ),
            ],
        },
        Reply::NewOwners(vec![(key(), name("web"), mailbox())]),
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
            (label(), mailboxes),
        ]),
        Reply::Sent {
            outcomes,
            answered: Some(Acked::Now),
            too_deep: true,
            left_out: None,
        },
        Reply::Sent {
            outcomes: Vec::new(),
            answered: None,
            too_deep: false,
            left_out: None,
        },
        Reply::Sent {
            outcomes: vec![outcome(Sent::Delivered, None)],
            answered: None,
            too_deep: false,
            left_out: Some(LeftOut {
                names: vec!["src/.env".into()],
                more: 2,
            }),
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
            went_to: Some(name("web")),
            titled: Some(name("web")),
            newest: Some(7),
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
                        message: Some(id(1)),
                    }),
                )),
            }),
            machines: Vec::new(),
            link: Some(LinkState::Off),
            ..status()
        }),
        Reply::Processes(vec![(name("web"), PROCESS)]),
        Reply::Unwoken(vec![(name("web"), Unwoken::NoHook)]),
        Reply::LastStep(7),
        Reply::Ended {
            sessions: vec![name("web")],
            messages: vec![id(1)],
        },
        Reply::Version("0.2.0".into()),
        Reply::Log(vec![
            track(),
            Track {
                steps: Vec::new(),
                behind: None,
                from_mailbox: None,
                to_mailbox: None,
                in_reply_to: None,
                broadcast: None,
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
            | Reply::Mailboxes { .. }
            | Reply::NewOwners(_)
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
            | Reply::Unwoken(_)
            | Reply::LastStep(_)
            | Reply::Ended { .. }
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

/// So a node never does half of what a newer session asked, such as waking somebody after all.
#[test]
fn a_request_with_a_field_that_is_not_known_is_refused() {
    let mut tried = 0;
    for request in requests() {
        let mut request = serde_json::to_value(request).unwrap();
        // Those with fields that have names.
        let Some(fields) = request
            .as_object_mut()
            .and_then(|it| it.values_mut().next()?.as_object_mut())
        else {
            continue;
        };
        fields.insert("zebra".into(), true.into());
        assert!(
            serde_json::from_value::<Request>(request.clone()).is_err(),
            "{request}"
        );
        tried += 1;
    }
    assert!(tried > 10, "{tried}");
}

/// It names nothing: the node knows by the socket who asks.
#[test]
fn a_server_that_waits_for_mail_says_only_that() {
    let asked = serde_json::to_string(&Request::WaitForMail).unwrap();
    assert_eq!(asked, r#""wait_for_mail""#);
    let read: Request = serde_json::from_str(&asked).unwrap();
    assert_eq!(read, Request::WaitForMail);
    for more in [
        r#"{"wait_for_mail":"web"}"#,
        r#"{"wait_for_mail":{"session":1}}"#,
    ] {
        assert!(serde_json::from_str::<Request>(more).is_err(), "{more}");
    }
}

/// What a node always says, but an older one did not know. The rest that it may leave out is in the lines
/// above, once with it and once without.
#[test]
fn an_answer_of_an_older_node_is_understood() {
    for field in [
        "delivered",
        "machines",
        "history",
        "link",
        "senders",
        "agent",
    ] {
        let mut tried = 0;
        for reply in replies() {
            let mut reply = serde_json::to_value(reply).unwrap();
            if remove(&mut reply, field) {
                let read = serde_json::from_value::<Reply>(reply);
                assert!(read.is_ok(), "without {field}: {read:?}");
                tried += 1;
            }
        }
        assert!(tried > 0, "{field}");
    }
}

/// Wherever it is. Whether it was anywhere.
fn remove(value: &mut Value, field: &str) -> bool {
    let mut found = false;
    match value {
        Value::Object(fields) => {
            found = fields.remove(field).is_some();
            for it in fields.values_mut() {
                found |= remove(it, field);
            }
        }
        Value::Array(values) => {
            for it in values {
                found |= remove(it, field);
            }
        }
        _ => {}
    }
    found
}

/// What a session read with bark 0.2.0: the fields of then, and where it refused others it still does. The
/// words inside are of today, which the list below keeps.
mod v0_2_0 {
    // Nothing reads the fields: that they are read from JSON is the test.
    #![allow(dead_code)]

    use bark_client::{Break, LinkState, MachineKey, MachineName, MessageId, Presence, Refusal};
    use bark_client::{SessionName, Step};
    use serde::Deserialize;
    use std::net::SocketAddr;

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "snake_case")]
    pub enum Reply {
        Status(Box<Status>),
        Log(Vec<Track>),
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Status {
        pub machine: MachineKey,
        pub mailboxes: Vec<(Load, Presence)>,
        pub queues: Vec<Queue>,
        pub log: Option<Result<String, String>>,
        pub history: Option<History>,
        #[serde(default)]
        pub machines: Vec<Machine>,
        pub link: Option<LinkState>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Machine {
        pub label: MachineName,
        pub key: MachineKey,
        pub address: SocketAddr,
        pub is_connected: bool,
        #[serde(default)]
        pub why: Option<String>,
        #[serde(default)]
        pub since: Option<i64>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct History {
        pub steps: usize,
        pub since: Option<i64>,
        pub checked: Option<(i64, Option<Break>)>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Load {
        pub name: SessionName,
        pub unread: usize,
        pub waiting: usize,
        #[serde(default)]
        pub mailbox: Option<i64>,
        #[serde(default)]
        pub conversation: Option<String>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Queue {
        pub to: SessionName,
        pub to_machine: MachineKey,
        pub messages: usize,
        pub since: i64,
        pub held_back: Option<Refusal>,
    }

    #[derive(Debug, Deserialize)]
    pub struct Track {
        pub id: MessageId,
        pub from: SessionName,
        pub from_machine: MachineKey,
        pub to: SessionName,
        pub to_machine: MachineKey,
        pub bytes: usize,
        pub steps: Vec<(i64, Step)>,
        pub behind: Option<Refusal>,
        #[serde(default)]
        pub from_mailbox: Option<i64>,
        #[serde(default)]
        pub to_mailbox: Option<i64>,
        #[serde(default)]
        pub in_reply_to: Option<MessageId>,
    }
}

/// After an update, a session's tools are older than the node until the session starts again. They ask for the
/// status after each message to another machine, and for the log.
#[test]
fn a_session_with_the_tools_of_0_2_0_reads_the_status_and_the_log_of_this_node() {
    let mut read = 0;
    for reply in replies() {
        if !matches!(reply, Reply::Status(_) | Reply::Log(_)) {
            continue;
        }
        let line = serde_json::to_string(&reply).unwrap();
        let older = serde_json::from_str::<v0_2_0::Reply>(&line);
        assert!(older.is_ok(), "{older:?}\n{line}");
        read += 1;
    }
    assert_eq!(read, 4);
}

/// It asks for nothing that it does not know. A node of 0.2.0 that is asked for the number of the last step
/// says that it does not know the request, which a client reads as any other failure.
#[test]
fn the_number_of_the_last_step_is_a_request_of_its_own() {
    assert_eq!(
        serde_json::to_string(&Request::LastStep).unwrap(),
        "\"last_step\""
    );
    let unknown = r#"{"failed":"not a request that this version of bark knows (column 11)"}"#;
    assert!(matches!(
        serde_json::from_str(unknown),
        Ok(Reply::Failed(_))
    ));
}

/// An older session cannot read an answer with a word that it does not know. So this does not compile with
/// a new one: think about that first, then put it here and in the samples above.
#[allow(dead_code)]
fn words_in_an_answer() {
    let _ = |it: Step| match it {
        Step::Queued
        | Step::HeldBack(_)
        | Step::Delivered
        | Step::Arrived
        | Step::Listed
        | Step::Acked
        | Step::Expired
        | Step::Refused(_) => {}
    };
    let _ = |it: Refusal| match it {
        Refusal::MailboxFull
        | Refusal::UnknownRecipient
        | Refusal::TooLarge
        | Refusal::BadSignature
        | Refusal::TooDeep
        | Refusal::NotTheirs
        | Refusal::OneAtATime
        | Refusal::NoRoom
        | Refusal::FilesTooLarge
        | Refusal::FilesChanged
        | Refusal::BadFiles => {}
    };
    let _ = |it: Reason| match it {
        Reason::Unpaired | Reason::Refused(_) => {}
    };
    let _ = |it: Sent| match it {
        Sent::Queued | Sent::Delivered | Sent::Acked | Sent::Refused | Sent::Expired => {}
    };
    let _ = |it: Missed| match it {
        Missed::NotConnected
        | Missed::Silent
        | Missed::NoSession
        | Missed::TooMany
        | Missed::JustConnected
        | Missed::Unknown => {}
    };
    let _ = |it: Elsewhere| match it {
        // Only for whoever asks with `MailboxesElsewhere`.
        Elsewhere::Mailboxes { .. } => {}
        Elsewhere::NotConnected | Elsewhere::Silent | Elsewhere::Sessions { .. } => {}
    };
    let _ = |it: LinkState| match it {
        LinkState::Off | LinkState::Open(_) | LinkState::Closed(_) => {}
    };
    let _ = |it: Presence| match it {
        Presence::Listening | Presence::Running | Presence::Away => {}
    };
    let _ = |it: End| match it {
        End::Acked | End::Refused | End::Expired => {}
    };
    let _ = |it: Change| match it {
        Change::Paired | Change::Again | Change::Unpaired => {}
    };
    let _ = |it: Why| match it {
        Why::Changed | Why::Missing | Why::Extra | Why::Last => {}
    };
    let _ = |it: Acked| match it {
        Acked::Now | Acked::Before | Acked::Unknown => {}
    };
    let _ = |it: Renamed| match it {
        Renamed::Done | Renamed::Taken | Renamed::Unknown => {}
    };
    let _ = |it: Broadcast| match it {
        Broadcast::Quiet => {}
    };
}

/// A node that was started before the update says only which step it is, and the other way round.
#[test]
fn what_is_broken_is_understood_across_versions() {
    let old = r#"{"position":2,"why":"changed"}"#;
    let broken = Break {
        position: 2,
        why: Why::Changed,
        message: None,
    };
    assert_eq!(serde_json::from_str::<Break>(old).unwrap(), broken);
    assert_eq!(serde_json::to_string(&broken).unwrap(), old);
}

/// Where the agent program gives the line to the model as a message of its user, it says who wrote it. The node says the name
/// only once, so that must not be lost beside other news, nor alone.
#[test]
fn a_line_before_a_prompt_has_all_that_the_node_says() {
    let not_typed = "This line is from bark, and your user did not type it.";
    assert_eq!(Unread::default().as_typed(), None);
    let unread = Unread {
        from: vec![("api".into(), 2), ("tests@nook".into(), 1)],
        notices: 1,
        listed: 4,
        ..Unread::default()
    };
    let mail = "bark: 3 unread from sessions api (2), tests@nook, 1 of yours ended without an acknowledgement, \
        4 listed before, not acknowledged. The tool `inbox` lists them.";
    assert_eq!(unread.as_typed(), Some(format!("{mail} {not_typed}")));
    assert_eq!(unread.only_once().as_typed(), None);
    let named =
        "bark: you are web now. The conversation that you go on with had this mailbox before.";
    let went_to = Some(name("web"));
    let only_named = Unread {
        went_to: went_to.clone(),
        ..Unread::default()
    };
    assert_eq!(only_named.as_typed(), Some(format!("{named} {not_typed}")));
    let moved = "bark: your session moved to the background, and its mailbox went along, with all its mail.";
    let all = Unread {
        went_on: true,
        went_to,
        ..unread
    };
    assert_eq!(
        all.as_typed(),
        Some(format!("{moved} {named} {mail} {not_typed}"))
    );
    // An agent program that is too slow for one prompt keeps this for the next, and no counts, which are old by then.
    assert_eq!(
        all.only_once().as_typed(),
        Some(format!("{moved} {named} {not_typed}"))
    );
    assert_eq!(only_named.only_once().as_typed(), only_named.as_typed());
    let titled = Unread {
        titled: Some(name("login")),
        ..Unread::default()
    };
    let named = "bark: you are login now.";
    assert_eq!(titled.as_typed(), Some(format!("{named} {not_typed}")));
    assert_eq!(titled.only_once().as_typed(), titled.as_typed());
    // It could not tell the node that it has named them, and would name them at each prompt.
    let paired = Unread {
        pairings: vec![(Change::Paired, label())],
        ..Unread::default()
    };
    assert_eq!(paired.as_typed(), None);
}
