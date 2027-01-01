//! Two machines do random things while messages, answers and whole nodes get lost. The rules of the
//! delivery contract must hold after every step, and every message must end.
//!
//! A failing sequence is cut down to its shortest form and kept in `proptest-regressions`, where
//! every later run starts. `PROPTEST_CASES=5000` makes a run longer.

mod common;

use common::Handed;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{Draft, EXPIRY_MAX, End, MessageId, Refusal, SessionName, SigningKey, Text};
use bark_store::{
    Acked, Limits, Pairing, Part, Partner, Received, Renamed, Sent, Step as Noted, Store, StoreKey,
};
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 3,
};
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// What the network takes away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lost {
    Nothing,
    Message,
    Answer,
}

/// `at` is a machine, 0 or 1. The other numbers pick something that exists, if there is anything.
#[derive(Debug, Clone)]
enum Step {
    Send {
        at: usize,
        session: usize,
        to: usize,
        hours: u32,
        /// Answers the first message in the mailbox, if there is one.
        reply: bool,
    },
    Deliver {
        at: usize,
        lost: Lost,
        twice: bool,
    },
    /// Answers that seemed lost arrive after all.
    LateAnswers,
    Receipts {
        at: usize,
        lost: Lost,
    },
    List {
        at: usize,
        session: usize,
    },
    Ack {
        at: usize,
        session: usize,
        which: usize,
    },
    Announce {
        at: usize,
        session: usize,
    },
    Rename {
        at: usize,
        session: usize,
    },
    Leave {
        at: usize,
        session: usize,
    },
    Enter {
        at: usize,
        session: usize,
        /// It still knows the name of its mailbox.
        knows: bool,
    },
    Wait {
        hours: u32,
    },
    Sweep {
        at: usize,
    },
    Restart {
        at: usize,
    },
    /// The user of this machine ends the pairing. The other one does not know.
    Unpair {
        at: usize,
    },
    Pair {
        at: usize,
    },
}

fn step() -> impl Strategy<Value = Step> {
    let at = || 0..2_usize;
    let session = || 0..2_usize;
    let lost = || {
        prop_oneof![
            3 => Just(Lost::Nothing),
            1 => Just(Lost::Message),
            1 => Just(Lost::Answer),
        ]
    };
    let hours = || {
        prop_oneof![
            Just(1_u32),
            Just(24),
            Just(24 * 8),
            Just(24 * 29),
            Just(24 * 30)
        ]
    };
    prop_oneof![
        8 => (at(), session(), 0..8_usize, hours(), any::<bool>()).prop_map(
            |(at, session, to, hours, reply)| Step::Send { at, session, to, hours, reply }
        ),
        8 => (at(), lost(), any::<bool>())
            .prop_map(|(at, lost, twice)| Step::Deliver { at, lost, twice }),
        1 => Just(Step::LateAnswers),
        4 => (at(), lost()).prop_map(|(at, lost)| Step::Receipts { at, lost }),
        2 => (at(), session()).prop_map(|(at, session)| Step::List { at, session }),
        4 => (at(), session(), 0..3_usize)
            .prop_map(|(at, session, which)| Step::Ack { at, session, which }),
        1 => (at(), session()).prop_map(|(at, session)| Step::Announce { at, session }),
        2 => (at(), session()).prop_map(|(at, session)| Step::Rename { at, session }),
        1 => (at(), session()).prop_map(|(at, session)| Step::Leave { at, session }),
        2 => (at(), session(), any::<bool>())
            .prop_map(|(at, session, knows)| Step::Enter { at, session, knows }),
        3 => hours().prop_map(|hours| Step::Wait { hours }),
        2 => at().prop_map(|at| Step::Sweep { at }),
        2 => at().prop_map(|at| Step::Restart { at }),
        1 => at().prop_map(|at| Step::Unpair { at }),
        2 => at().prop_map(|at| Step::Pair { at }),
    ]
}

/// A mailbox and whoever has it now.
struct Session {
    name: SessionName,
    live: bool,
    /// When it left, or went with its node.
    left: Duration,
    /// It may have lost its mailbox once, and the notices with it.
    was_away_long: bool,
}

struct Machine {
    store: Option<Store>,
    path: PathBuf,
    key: SigningKey,
    sessions: Vec<Session>,
    /// All names that were ever used here.
    names: Vec<SessionName>,
    /// Who gave up which of them, and when.
    renamed: HashMap<SessionName, (usize, Duration)>,
    accepted: usize,
    is_paired: bool,
}

/// What must be known about a message to judge the stores.
struct Fact {
    from: usize,
    session: usize,
    to: SessionName,
    number: usize,
    /// When it expires.
    until: Duration,
    /// The session that got it.
    reader: Option<usize>,
    /// The other machine said that it has it. The answer may have been lost.
    arrived: bool,
    /// That answer came back.
    answered: bool,
    acked: bool,
    refused: bool,
    /// Its sender's machine ended the pairing before it heard of an end.
    unpaired: bool,
    end: Option<(Sent, Duration)>,
}

struct World {
    machines: Vec<Machine>,
    facts: HashMap<MessageId, Fact>,
    late: Vec<(usize, MessageId)>,
    /// Passed since the start. Each machine's clock shows it with another date.
    time: Arc<Mutex<Duration>>,
    _folder: TempDir,
}

/// The first day of the first machine's clock. After the first bark with a history: see `ALL_HAVE_ONE`.
const START: Duration = Duration::from_secs(25_000 * 24 * 60 * 60);

async fn open(path: &Path, time: &Arc<Mutex<Duration>>, machine: usize) -> Store {
    let time = Arc::clone(time);
    let start = SystemTime::UNIX_EPOCH + START * (machine as u32 + 1);
    Store::open(path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap()
        .with_clock(move || start + *time.lock().unwrap())
}

/// Not that of its folder. `Step::Rename` gives such names.
fn is_chosen(name: &SessionName) -> bool {
    name.as_str().starts_with('n')
}

/// On machine 0 both sessions run in one folder.
fn folder(at: usize, session: usize) -> PathBuf {
    format!("/src/s{}", at * session).into()
}

impl World {
    async fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let time = Arc::new(Mutex::new(Duration::ZERO));
        let mut machines = Vec::new();
        for number in 0..2 {
            let path = home.path().join(format!("{number}.db"));
            let mut store = open(&path, &time, number).await;
            let mut sessions = Vec::new();
            for session in 0..2 {
                sessions.push(Session {
                    name: store.enter(&folder(number, session), None).await.unwrap(),
                    live: true,
                    left: Duration::ZERO,
                    was_away_long: false,
                });
            }
            machines.push(Machine {
                store: Some(store),
                path,
                key: SigningKey::from_bytes(&[number as u8 + 1; 32]),
                names: sessions
                    .iter()
                    .map(|session| session.name.clone())
                    .collect(),
                sessions,
                renamed: HashMap::new(),
                accepted: 0,
                is_paired: false,
            });
        }
        let mut world = Self {
            machines,
            facts: HashMap::new(),
            late: Vec::new(),
            time,
            _folder: home,
        };
        for at in 0..2 {
            world.pair(at).await;
        }
        world
    }

    async fn pair(&mut self, at: usize) {
        let own = self.machines[at].key.machine_key();
        let other = Partner {
            machine: self.machines[1 - at].key.machine_key(),
            link: [1 - at as u8; 32],
            address: "192.0.2.7:4500".parse().unwrap(),
        };
        let label = "other".parse().unwrap();
        let paired = self.store(at).pair(&own, &label, &other).await.unwrap();
        assert_eq!(paired, Pairing::Done { before: None });
        self.machines[at].is_paired = true;
    }

    /// Else the link lets nothing through.
    fn are_paired(&self) -> bool {
        self.machines.iter().all(|machine| machine.is_paired)
    }

    fn now(&self) -> Duration {
        *self.time.lock().unwrap()
    }

    fn store(&mut self, at: usize) -> &mut Store {
        self.machines[at].store.as_mut().unwrap()
    }

    /// The name of a session, if it is there.
    fn live(&self, at: usize, session: usize) -> Option<SessionName> {
        let session = &self.machines[at].sessions[session];
        session.live.then(|| session.name.clone())
    }

    async fn run(&mut self, step: Step) {
        match step {
            Step::Send {
                at,
                session,
                to,
                hours,
                reply,
            } => {
                self.send(at, session, to, HOUR * hours, reply).await;
            }
            Step::Deliver { at, lost, twice } => {
                self.deliver(at, lost, twice).await;
            }
            Step::LateAnswers => {
                for (at, id) in std::mem::take(&mut self.late) {
                    let by = self.machines[1 - at].key.machine_key();
                    self.store(at).accepted(&by, id).await.unwrap();
                    let fact = self.facts.get_mut(&id).unwrap();
                    fact.answered |= fact.end.is_none();
                }
            }
            Step::Receipts { at, lost } => {
                self.receipts(at, lost).await;
            }
            Step::List { at, session } => {
                self.list(at, session).await;
            }
            Step::Ack { at, session, which } => self.ack(at, session, which).await,
            Step::Announce { at, session } => {
                let Some(name) = self.live(at, session) else {
                    return;
                };
                let waiting = self.waiting(at, session).len();
                let new = self.store(at).announce(&name).await.unwrap();
                assert!(new.len() <= waiting, "D9");
                let again = self.store(at).announce(&name).await.unwrap();
                assert!(again.is_empty(), "D9: announced twice");
            }
            Step::Rename { at, session } => {
                let Some(old) = self.live(at, session) else {
                    return;
                };
                let number = self.machines[at].names.len();
                let new: SessionName = format!("n{number}").parse().unwrap();
                let renamed = self.store(at).rename(&old, &new).await.unwrap();
                assert_eq!(renamed, Renamed::Done);
                let now = self.now();
                self.machines[at].renamed.insert(old, (session, now));
                self.machines[at].sessions[session].name = new.clone();
                self.machines[at].names.push(new);
            }
            Step::Leave { at, session } => {
                let Some(name) = self.live(at, session) else {
                    return;
                };
                self.store(at).leave(&name).await.unwrap();
                let now = self.now();
                let session = &mut self.machines[at].sessions[session];
                (session.live, session.left) = (false, now);
            }
            Step::Enter { at, session, knows } => self.enter(at, session, knows).await,
            Step::Wait { hours } => *self.time.lock().unwrap() += HOUR * hours,
            Step::Sweep { at } => {
                self.store(at).sweep().await.unwrap();
                self.check_history(at).await;
            }
            Step::Restart { at } => {
                drop(self.machines[at].store.take());
                let store = open(&self.machines[at].path, &self.time, at).await;
                self.machines[at].store = Some(store);
                // They return in another order than they first came.
                for session in [1, 0] {
                    if let Some(name) = self.live(at, session) {
                        let its = folder(at, session);
                        let entered = self.store(at).enter(&its, Some(&name));
                        assert_eq!(entered.await.unwrap(), name, "it gets its own back");
                    }
                }
            }
            Step::Unpair { at } => self.unpair(at).await,
            Step::Pair { at } => self.pair(at).await,
        }
    }

    async fn unpair(&mut self, at: usize) {
        let before = self.store(at).unpair(&"other".parse().unwrap()).await;
        let link = [1 - at as u8; 32];
        assert_eq!(before.unwrap(), self.machines[at].is_paired.then_some(link));
        self.machines[at].is_paired = false;
        let sent = |fact: &&mut Fact| fact.from == at && fact.end.is_none();
        for fact in self.facts.values_mut().filter(sent) {
            fact.unpaired = true;
        }
    }

    async fn enter(&mut self, at: usize, session: usize, knows: bool) {
        if self.live(at, session).is_some() {
            return;
        }
        let before = self.machines[at].sessions[session].name.clone();
        // One with a chosen name knows its conversation, as `claude --resume` tells it. Without that it
        // would begin anew, and the mailbox would wait for nobody here.
        let before = (knows || is_chosen(&before)).then_some(before);
        let knows = before.is_some();
        let its = folder(at, session);
        let all = self.store(at).mailboxes().await.unwrap();
        let entered = self.store(at).enter(&its, before.as_ref());
        let name = entered.await.unwrap();

        let now = self.now();
        let machine = &mut self.machines[at];
        let kept = |session: &Session| !session.live && now - session.left < DAY * 30;
        let own = &machine.sessions[session];
        // Whose mailbox it got: its own, or the free one of the other session in this folder.
        let other = 1 - session;
        let shared = its == folder(at, other) && !machine.sessions[other].live;
        let got = match shared && name != own.name && name == machine.sessions[other].name {
            true => other,
            false => session,
        };
        if got == other {
            assert!(!is_chosen(&name), "it was to wait for its own session");
        }
        if kept(own) {
            assert!(name == own.name || (!knows && got == other), "D15: lost");
        } else if shared
            && kept(&machine.sessions[other])
            && !is_chosen(&machine.sessions[other].name)
        {
            // Its own is too old, but stays until the next sweep.
            let has_own = name == own.name && all.contains(&(name.clone(), false));
            assert!(got == other || has_own, "there was a free one");
        }

        let mailbox = &mut machine.sessions[got];
        mailbox.was_away_long |= !kept(mailbox);
        (mailbox.name, mailbox.live) = (name.clone(), true);
        let rest = &mut machine.sessions[1 - got];
        if rest.name == name {
            // That mailbox is gone, and this is a new one with its name.
            rest.name = "gone".parse().unwrap();
        }
        if !machine.names.contains(&name) {
            machine.names.push(name);
        }
    }

    async fn send(&mut self, at: usize, session: usize, to: usize, time: Duration, reply: bool) {
        let Some(from) = self
            .live(at, session)
            .filter(|_| self.machines[at].is_paired)
        else {
            return;
        };
        let answered = match reply {
            true => self.list(at, session).await.first().copied(),
            false => None,
        };
        let there = &self.machines[1 - at];
        // One number too many: a name that was never seen.
        let to = match there.names.get(to % (there.names.len() + 1)) {
            Some(name) => name.clone(),
            None => "nobody".parse().unwrap(),
        };
        let number = self.facts.len();
        let message = self.machines[at].key.sign(Draft {
            id: MessageId::random(),
            from,
            from_id: None,
            to: to.clone(),
            to_machine: there.key.machine_key(),
            in_reply_to: answered,
            depth: 0,
            broadcast: None,
            no_hurry: false,
            sent_at_ms: 0,
            content_type: None,
            text: Text::from(number.to_string()),
        });
        let acked = self
            .store(at)
            .queue(from_ref(&message), time)
            .await
            .unwrap();
        assert_eq!(acked, answered.map(|_| Acked::Now), "D6");
        if let Some(id) = answered {
            self.facts.get_mut(&id).unwrap().acked = true;
        }
        let fact = Fact {
            from: at,
            session,
            to,
            number,
            until: self.now() + time,
            reader: None,
            arrived: false,
            answered: false,
            acked: false,
            refused: false,
            unpaired: false,
            end: None,
        };
        self.facts.insert(message.message().id, fact);
    }

    /// From machine `at` to the other one. Returns how many answers came back.
    async fn deliver(&mut self, at: usize, lost: Lost, twice: bool) -> usize {
        if !self.are_paired() {
            return 0;
        }
        let (here, there) = (self.machines[at].key.machine_key(), 1 - at);
        let to = self.machines[there].key.machine_key();
        let offered = self.store(at).offered(&to, 4).await.unwrap();
        let mut answers = 0;
        for offer in offered {
            if lost == Lost::Message {
                continue;
            }
            let id = offer.message.id;
            let message = offer.message.verify().unwrap();
            assert_eq!(message.message().from_machine, here);
            if twice {
                // A machine that got the message hands it on, here the one it is for.
                let again =
                    self.store(there)
                        .receive(&to, &to, &message, offer.expires_in, &LIMITS);
                let refused = Received::Refused(Refusal::BadSignature);
                assert_eq!(again.await.unwrap(), refused, "handed on");
            }
            let mut answer = None;
            for _ in 0..=usize::from(twice) {
                let received = self
                    .store(there)
                    .handed(&message, offer.expires_in, &LIMITS);
                let received = received.await.unwrap();
                let fact = self.facts.get_mut(&id).unwrap();
                if fact.arrived {
                    assert_eq!(received, Received::Accepted, "D2: {}", fact.number);
                } else if received == Received::Accepted {
                    fact.arrived = true;
                    self.arrived(there, id);
                    self.machines[there].accepted += 1;
                }
                answer = Some(received);
            }
            if lost == Lost::Answer {
                if answer == Some(Received::Accepted) {
                    self.late.push((at, id));
                }
                continue;
            }
            answers += 1;
            match answer.unwrap() {
                Received::Accepted => {
                    self.facts.get_mut(&id).unwrap().answered = true;
                    self.store(at).accepted(&to, id).await.unwrap();
                }
                Received::Refused(reason) => {
                    let fact = self.facts.get_mut(&id).unwrap();
                    fact.refused |= reason != Refusal::MailboxFull;
                    let to_session = fact.to.clone();
                    if reason == Refusal::UnknownRecipient {
                        self.check_unknown(there, &to_session);
                    }
                    self.store(at).refused(&to, id, reason).await.unwrap();
                }
            }
        }
        answers
    }

    /// Who reads mail for a name.
    fn reader(&self, at: usize, name: &SessionName) -> Option<usize> {
        let machine = &self.machines[at];
        let has = |session: &Session| session.name == *name;
        let old = machine.renamed.get(name).map(|(session, _)| *session);
        machine.sessions.iter().position(has).or(old)
    }

    /// D5: a message never passes one that was sent before it to the same mailbox.
    fn arrived(&mut self, at: usize, id: MessageId) {
        let reader = self.reader(at, &self.facts[&id].to);
        assert!(reader.is_some(), "D15: nobody reads this");
        self.facts.get_mut(&id).unwrap().reader = reader;
        let new = &self.facts[&id];
        for fact in self.facts.values() {
            let queue = (fact.from, fact.session, &fact.to) == (new.from, new.session, &new.to);
            if queue && fact.arrived {
                let (before, now) = (fact.number, new.number);
                assert!(before <= now, "D5: {before} arrived before {now}");
            }
        }
    }

    /// What a session still has to read.
    fn waiting(&self, at: usize, session: usize) -> HashSet<MessageId> {
        let now = self.now();
        let waits = |fact: &Fact| {
            let here = fact.from != at && fact.reader == Some(session);
            here && fact.arrived && !fact.acked && fact.until > now
        };
        let facts = self.facts.iter().filter(|(_, fact)| waits(fact));
        facts.map(|(id, _)| *id).collect()
    }

    /// D15 and D16: only a name that nobody has, and that no longer forwards, is unknown.
    fn check_unknown(&self, at: usize, name: &SessionName) {
        let machine = &self.machines[at];
        let has = |session: &Session| {
            let away = match session.live {
                true => Duration::ZERO,
                false => self.now() - session.left,
            };
            away < DAY * 30
        };
        for session in machine.sessions.iter().filter(|session| has(session)) {
            assert_ne!(session.name, *name, "D15: refused");
        }
        if let Some((session, since)) = machine.renamed.get(name)
            && has(&machine.sessions[*session])
        {
            assert!(
                self.now() - *since >= DAY * 7,
                "D16: {name} does not forward"
            );
        }
    }

    /// How machine `at` tells the other one what became of its messages.
    async fn receipts(&mut self, at: usize, lost: Lost) -> usize {
        if !self.are_paired() {
            return 0;
        }
        let (here, there) = (self.machines[at].key.machine_key(), 1 - at);
        let to = self.machines[there].key.machine_key();
        let receipts = self.store(at).receipts(&to, 4).await.unwrap();
        for receipt in &receipts {
            let fact = &self.facts[&receipt.id];
            assert_eq!(fact.acked, receipt.end == End::Acked, "{}", fact.number);
            if lost == Lost::Message {
                continue;
            }
            self.store(there).ended(&here, *receipt).await.unwrap();
            if lost == Lost::Nothing {
                self.store(at).confirmed(&to, receipt.id).await.unwrap();
            }
        }
        receipts.len()
    }

    async fn list(&mut self, at: usize, session: usize) -> Vec<MessageId> {
        let Some(name) = self.live(at, session) else {
            return Vec::new();
        };
        let waiting = self
            .store(at)
            .mailbox(&name, Part::ALL)
            .await
            .unwrap()
            .messages;
        let mut latest = HashMap::new();
        let mut ids = Vec::new();
        for waiting in waiting {
            let id = waiting.message.id;
            let fact = &self.facts[&id];
            assert!(fact.arrived && !fact.acked, "D2: {} came back", fact.number);
            let queue = (fact.session, fact.to.clone());
            if let Some(before) = latest.insert(queue, fact.number) {
                assert!(before < fact.number, "D5: {before} before {}", fact.number);
            }
            ids.push(id);
        }
        let (shown, waiting) = (ids.iter().copied().collect(), self.waiting(at, session));
        match self.machines[at].sessions[session].was_away_long {
            true => assert!(waiting.is_superset(&shown), "D1"),
            false => assert_eq!(shown, waiting, "D1"),
        }
        ids
    }

    async fn ack(&mut self, at: usize, session: usize, which: usize) {
        let Some(name) = self.live(at, session) else {
            return;
        };
        let ids = self.list(at, session).await;
        let Some(&id) = ids.get(which) else { return };
        let from = self.machines[1 - at].key.machine_key();
        let acked = self.store(at).ack(&name, &from, id).await.unwrap();
        assert_eq!(acked, Acked::Now);
        self.facts.get_mut(&id).unwrap().acked = true;
    }

    /// What must hold at any time.
    async fn check(&mut self) {
        let now = self.now();
        for (id, fact) in &mut self.facts {
            let store = self.machines[fact.from].store.as_ref().unwrap();
            let sent = store.sent(*id).await.unwrap();
            let number = fact.number;
            match (fact.end, sent) {
                (Some((end, _)), Some(sent)) => assert_eq!(end, sent, "D10: {number}"),
                (Some((_, at)), None) => assert!(now - at >= DAY * 30, "{number} forgotten"),
                (None, None) => panic!("D1: {number} is gone"),
                (None, Some(Sent::Queued)) => {
                    assert!(!fact.answered && !fact.unpaired, "{number}");
                }
                (None, Some(Sent::Delivered)) => {
                    assert!(fact.answered && !fact.unpaired, "D1: {number}");
                }
                (None, Some(sent)) => {
                    match sent {
                        Sent::Acked => assert!(fact.acked, "{number} was not read"),
                        Sent::Refused => {
                            assert!(fact.unpaired || fact.refused && !fact.arrived, "{number}");
                        }
                        _ => {
                            let readers = &self.machines[1 - fact.from].sessions;
                            let abandoned = fact.reader.is_some_and(|reader| {
                                let Session {
                                    live,
                                    left,
                                    was_away_long,
                                    ..
                                } = readers[reader];
                                was_away_long || !live && now - left >= DAY * 30
                            });
                            assert!(fact.until <= now || abandoned, "D17: {number} is early");
                            // Without the answer, its sender could not know that it arrived.
                            assert!(!fact.acked || !fact.answered, "{number} was read");
                        }
                    }
                    fact.end = Some((sent, now));
                }
            }
        }
    }

    /// The chain holds, and has a row for each step that is not too old. After a sweep, when
    /// everything that ran out is noted.
    async fn check_history(&mut self, at: usize) {
        let own = self.machines[at].key.machine_key();
        let oldest = START * (at as u32 + 1) + self.now();
        let oldest = i64::try_from((oldest - DAY * 30).as_millis()).unwrap();
        let store = self.store(at);
        assert_eq!(store.check(&own).await.unwrap().broken, None);
        let mut noted: HashMap<String, Vec<String>> = HashMap::new();
        let not_messages = ["renamed", "paired", "unpaired"];
        for entry in store.history().await.unwrap() {
            if entry.at > oldest && !not_messages.contains(&entry.kind.as_str()) {
                noted.entry(entry.id).or_default().push(entry.kind);
            }
        }
        for track in store.tracks(&own, None, usize::MAX).await.unwrap() {
            let noted = noted.remove(&track.id.to_string()).unwrap_or_default();
            let (first, _) = track.steps[0];
            let kinds = track.steps.into_iter().map(|(_, step)| match step {
                Noted::Queued => "queued",
                Noted::HeldBack(_) => "held_back",
                Noted::Delivered => "delivered",
                Noted::Arrived => "arrived",
                Noted::Listed => "listed",
                Noted::Acked => "acked",
                Noted::Expired => "expired",
                Noted::Refused(_) => "refused",
            });
            let kinds: Vec<_> = kinds.collect();
            match first > oldest {
                true => assert_eq!(noted, kinds),
                // Its first rows may be gone already.
                false => {
                    assert!(kinds.ends_with(&noted.iter().map(String::as_str).collect::<Vec<_>>()))
                }
            }
        }
        assert!(noted.is_empty(), "rows without a message: {noted:?}");
    }

    /// The network works again, `late` or not, both are paired, and time passes. Now every message
    /// must end.
    async fn settle(&mut self, late: bool) {
        for at in 0..2 {
            self.pair(at).await;
        }
        let first = if late { EXPIRY_MAX } else { Duration::ZERO };
        for wait in [first, EXPIRY_MAX] {
            *self.time.lock().unwrap() += wait;
            for at in 0..2 {
                self.store(at).sweep().await.unwrap();
                self.check_history(at).await;
            }
            self.check().await;
            self.run(Step::LateAnswers).await;
            self.check().await;
            loop {
                let mut moved = 0;
                for at in 0..2 {
                    let before = self.machines[1 - at].accepted;
                    self.deliver(at, Lost::Nothing, false).await;
                    moved += self.machines[1 - at].accepted - before;
                    moved += self.receipts(at, Lost::Nothing).await;
                }
                self.check().await;
                if moved == 0 {
                    break;
                }
            }
        }
        for fact in self.facts.values() {
            assert!(fact.end.is_some(), "D10: {} never ended", fact.number);
        }
        self.check_notices().await;
    }

    /// D11, for the sessions that always had their mailbox.
    async fn check_notices(&mut self) {
        for at in 0..2 {
            for number in 0..2 {
                let session = &self.machines[at].sessions[number];
                if !session.live || session.was_away_long {
                    continue;
                }
                let name = session.name.clone();
                let store = self.machines[at].store.as_mut().unwrap();
                let told = store.notices(&name, usize::MAX).await.unwrap().notices;
                let ids: HashSet<_> = told.iter().map(|notice| notice.id).collect();
                assert_eq!(ids.len(), told.len(), "D11: told twice");
                for (id, fact) in &self.facts {
                    if (fact.from, fact.session) != (at, number) {
                        continue;
                    }
                    let kept = store.sent(*id).await.unwrap().is_some();
                    let bad = fact.end.is_some_and(|(end, _)| end != Sent::Acked);
                    assert_eq!(ids.contains(id), kept && bad, "D11: {}", fact.number);
                }
            }
        }
    }
}

fn play(steps: Vec<Step>, late: bool) {
    let mut runtime = tokio::runtime::Builder::new_current_thread();
    runtime.build().unwrap().block_on(async {
        let mut world = World::new().await;
        for step in steps {
            world.run(step).await;
            world.check().await;
        }
        world.settle(late).await;
    });
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(
            "proptest-regressions/sequences.txt",
        ))),
        ..ProptestConfig::with_cases(cases())
    })]

    #[test]
    fn d10_whatever_happens_every_message_ends_once(
        steps in prop::collection::vec(step(), 1..60),
        late in any::<bool>()
    ) {
        play(steps, late);
    }
}

/// Few by default: this runs before every push.
fn cases() -> u32 {
    let cases = std::env::var("PROPTEST_CASES").ok();
    cases.and_then(|cases| cases.parse().ok()).unwrap_or(32)
}

/// D1, D2 and D12 when a node stops right after it saved something: the other side never hears the
/// answer, and the step has to happen again.
#[test]
fn d12_a_node_may_stop_after_any_step() {
    let (nothing, answer) = (Lost::Nothing, Lost::Answer);
    let send = |at, reply| Step::Send {
        at,
        session: 0,
        to: 0,
        hours: 24,
        reply,
    };
    let deliver = |at, lost| Step::Deliver {
        at,
        lost,
        twice: false,
    };
    let receipts = |at, lost| Step::Receipts { at, lost };
    let script = |lost: [Lost; 4]| {
        vec![
            send(0, false),
            send(0, false),
            deliver(0, lost[0]),
            send(1, true),
            deliver(1, lost[1]),
            receipts(1, lost[2]),
            deliver(0, nothing),
            Step::Ack {
                at: 1,
                session: 0,
                which: 0,
            },
            Step::Ack {
                at: 0,
                session: 0,
                which: 0,
            },
            receipts(0, lost[3]),
        ]
    };
    for silent in 0..5 {
        let mut lost = [nothing; 4];
        if let Some(lost) = lost.get_mut(silent) {
            *lost = answer;
        }
        for stop in 0..script(lost).len() {
            for at in 0..2 {
                let mut steps = script(lost);
                steps.insert(stop + 1, Step::Restart { at });
                play(steps, false);
            }
        }
    }
}
