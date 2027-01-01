//! Sessions come, end, come back and go on with other conversations, while their mailboxes close and open. A
//! small model says after every step where each name, conversation and answer must lead.
//!
//! A failing walk is cut down to its shortest form and kept in `proptest-regressions`, where every later run
//! starts. `PROPTEST_CASES=5000` makes a run longer.

mod common;

use common::Handed;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{
    Draft, End, MachineKey, MessageId, Refusal, SessionName, SigningKey, Text, Verified,
};
use bark_store::{Acked, Comer, Limits, Receipt, Received, Renamed, Store, StoreKey};
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use tempfile::TempDir;

const FOLDER: &str = "/src/web";
const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 10_000,
};
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Nothing is old enough to be forgotten in a walk.
const LONGEST: Duration = Duration::from_secs(28 * 24 * 60 * 60);
const NAMES: [&str; 6] = ["web", "web-2", "web-3", "web-4", "front", "back"];
const CONVERSATIONS: [&str; 5] = ["one", "two", "three", "four", "five"];

/// The numbers pick something that exists, if there is anything.
#[derive(Debug, Clone)]
enum Step {
    /// A new window, with a conversation that no other has. A hook may name that too.
    Starts {
        conversation: usize,
        is_named: bool,
    },
    Ends(usize),
    /// The hook of a window names another conversation than its server said.
    GoesOn {
        window: usize,
        conversation: usize,
    },
    Renames {
        window: usize,
        to: usize,
    },
    /// The node looks which sessions have ended.
    Closes,
    Mail {
        to: usize,
    },
    Acks(usize),
    Asks {
        window: usize,
        arrives: bool,
    },
    QuestionEnds {
        which: usize,
        end: End,
    },
    /// A window hears how a question of its own ended.
    Hears(usize),
    /// Maybe late, and maybe to another name than the one that asked.
    Answer {
        which: usize,
        to: Option<usize>,
    },
    Time(Duration),
    Restart,
    ComesBack(usize),
}

fn step() -> impl Strategy<Value = Step> {
    let some = 0..1000_usize;
    let end = prop_oneof![2 => Just(End::Acked), 1 => Just(End::Refused)];
    let time = prop::sample::select(vec![DAY / 2880, DAY / 24, DAY, DAY * 3, DAY * 6]);
    prop_oneof![
        12 => (some.clone(), any::<bool>())
            .prop_map(|(conversation, is_named)| Step::Starts { conversation, is_named }),
        10 => some.clone().prop_map(Step::Ends),
        8 => (some.clone(), some.clone())
            .prop_map(|(window, conversation)| Step::GoesOn { window, conversation }),
        6 => (some.clone(), some.clone()).prop_map(|(window, to)| Step::Renames { window, to }),
        14 => Just(Step::Closes),
        14 => some.clone().prop_map(|to| Step::Mail { to }),
        8 => some.clone().prop_map(Step::Acks),
        8 => (some.clone(), any::<bool>())
            .prop_map(|(window, arrives)| Step::Asks { window, arrives }),
        8 => (some.clone(), end).prop_map(|(which, end)| Step::QuestionEnds { which, end }),
        4 => some.clone().prop_map(Step::Hears),
        8 => (some.clone(), prop::option::weighted(0.25, some.clone()))
            .prop_map(|(which, to)| Step::Answer { which, to }),
        5 => time.prop_map(Step::Time),
        2 => Just(Step::Restart),
        5 => some.prop_map(Step::ComesBack),
    ]
}

/// One of them, if there is any.
fn pick<T: Clone>(all: &[T], number: usize) -> Option<T> {
    (!all.is_empty()).then(|| all[number % all.len()].clone())
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn key(machine: u8) -> SigningKey {
    SigningKey::from_bytes(&[machine; 32])
}

fn other() -> MachineKey {
    key(2).machine_key()
}

/// From this machine, 1, to the other one, 2, or back.
fn message(by: u8, from: &str, to: &str, in_reply_to: Option<MessageId>) -> Verified {
    key(by).sign(Draft {
        id: MessageId::random(),
        from: name(from),
        from_id: None,
        to: name(to),
        to_machine: key(3 - by).machine_key(),
        in_reply_to,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    })
}

#[derive(Debug, Clone)]
struct Mailbox {
    name: String,
    is_open: bool,
    used_at: Duration,
    waiting: Vec<MessageId>,
    questions: Vec<MessageId>,
    notices: Vec<MessageId>,
    /// Whether anything ever came or went.
    is_used: bool,
}

impl Mailbox {
    fn is_empty(&self) -> bool {
        self.waiting.is_empty() && self.questions.is_empty() && self.notices.is_empty()
    }
}

#[derive(Debug, Clone)]
struct Window {
    id: usize,
    conversation: usize,
    mailbox: i64,
    is_connected: bool,
}

#[derive(Debug, Clone)]
struct Question {
    id: MessageId,
    /// Which asked, and what that was called then.
    mailbox: i64,
    name: String,
    is_open: bool,
}

/// What must be true, in the plainest form.
#[derive(Default)]
struct Model {
    mailboxes: BTreeMap<i64, Mailbox>,
    /// Which conversation has which mailbox.
    owners: HashMap<usize, i64>,
    /// The conversations that a hook has named.
    named: HashSet<usize>,
    /// Where an old name leads, and until when.
    forwards: HashMap<String, (i64, Duration)>,
    windows: Vec<Window>,
    asked: Vec<Question>,
    now: Duration,
    /// The last number that a mailbox got, and the last one of a window.
    last: i64,
    last_window: usize,
}

impl Model {
    fn at(&mut self, mailbox: i64) -> &mut Mailbox {
        self.mailboxes.get_mut(&mailbox).unwrap()
    }

    fn forward(&self, name: &str, is_open: bool) -> Option<i64> {
        let (mailbox, until) = self.forwards.get(name)?;
        let leads = *until > self.now && self.mailboxes[mailbox].is_open == is_open;
        leads.then_some(*mailbox)
    }

    /// The open mailbox that a name leads to.
    fn leads_to(&self, name: &str) -> Option<i64> {
        let mut all = self.mailboxes.iter();
        let named = all.find(|(_, it)| it.is_open && it.name == name);
        named
            .map(|(number, _)| *number)
            .or_else(|| self.forward(name, true))
    }

    /// Of an open one, or else of the one that had the name last, for 7 days.
    fn recipient(&self, name: &str) -> Option<i64> {
        let closed = self
            .mailboxes
            .iter()
            .filter(|(_, it)| !it.is_open && it.name == name && it.used_at + WEEK > self.now);
        let last = closed.max_by_key(|(number, it)| (it.used_at, **number));
        self.leads_to(name)
            .or_else(|| self.forward(name, false))
            .or(last.map(|(number, _)| *number))
    }

    /// Without asking for it: then it is none that leads to another one.
    fn may_have(&self, own: Option<i64>, name: &str) -> bool {
        let leads_to = self.leads_to(name);
        leads_to.is_none() || leads_to == own
    }

    /// Who asks for a name gets it unless another one has it now.
    fn may_take(&self, own: i64, name: &str) -> bool {
        let mut others = self.mailboxes.iter().filter(|(number, _)| **number != own);
        !others.any(|(_, it)| it.is_open && it.name == name)
    }

    fn free_name(&self) -> String {
        let default = |number| match number {
            1 => "web".to_owned(),
            number => format!("web-{number}"),
        };
        let mut all = (1..).map(default);
        all.find(|name| self.may_have(None, name)).unwrap()
    }

    fn opens(&mut self, mailbox: i64) {
        if self.mailboxes[&mailbox].is_open {
            return;
        }
        let had = self.mailboxes[&mailbox].name.clone();
        let name = match self.may_have(Some(mailbox), &had) {
            true => had,
            false => self.free_name(),
        };
        self.forwards.remove(&name);
        let it = self.at(mailbox);
        (it.is_open, it.name) = (true, name);
    }

    fn window_in(&self, mailbox: i64) -> Option<&Window> {
        self.windows.iter().find(|it| it.mailbox == mailbox)
    }

    fn connected(&self) -> Vec<Window> {
        let all = self.windows.iter().filter(|it| it.is_connected);
        all.cloned().collect()
    }

    /// The mailboxes of other windows that run and are not connected.
    fn held(&self, own: usize) -> Vec<SessionName> {
        let away = self
            .windows
            .iter()
            .filter(|it| !it.is_connected && it.id != own);
        away.map(|it| name(&self.mailboxes[&it.mailbox].name))
            .collect()
    }

    /// The window leaves its mailbox for that of the conversation.
    fn goes_on(&mut self, window: &Window, conversation: usize, to: i64) {
        let from = window.mailbox;
        let left = self.mailboxes[&from].clone();
        let now = self.now;
        let mut its = self.owners.iter().filter(|(_, it)| **it == from);
        let stays = its.any(|(conversation, _)| self.named.contains(conversation));
        if stays {
            self.at(from).used_at = now;
        } else {
            let is_used = left.is_used || self.forwards.values().any(|(it, _)| *it == from);
            self.mailboxes.remove(&from);
            let it = self.at(to);
            it.waiting.extend(left.waiting);
            it.questions.extend(left.questions);
            it.notices.extend(left.notices);
            it.is_used |= left.is_used;
            for mailbox in self.owners.values_mut().filter(|it| **it == from) {
                *mailbox = to;
            }
            for (mailbox, _) in self.forwards.values_mut().filter(|(it, _)| *it == from) {
                *mailbox = to;
            }
            for question in self.asked.iter_mut().filter(|it| it.mailbox == from) {
                question.mailbox = to;
            }
            self.opens(to);
            if is_used && self.mailboxes[&to].name != left.name {
                self.forwards.insert(left.name, (to, now + WEEK));
            }
        }
        self.opens(to);
        self.at(to).used_at = left.used_at;
        self.named.insert(conversation);
        let mut windows = self.windows.iter_mut();
        let its = windows.find(|it| it.id == window.id).unwrap();
        (its.mailbox, its.conversation) = (to, conversation);
    }
}

struct Walk {
    store: Option<Store>,
    time: Arc<Mutex<Duration>>,
    path: PathBuf,
    _folder: TempDir,
    model: Model,
}

async fn open(path: &Path, time: &Arc<Mutex<Duration>>) -> Store {
    let time = Arc::clone(time);
    let start = SystemTime::UNIX_EPOCH + DAY * 1000;
    Store::open(path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap()
        .with_clock(move || start + *time.lock().unwrap())
}

impl Walk {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let time = Arc::new(Mutex::new(Duration::ZERO));
        Self {
            store: Some(open(&path, &time).await),
            time,
            path,
            _folder: folder,
            model: Model::default(),
        }
    }

    fn store(&mut self) -> &mut Store {
        self.store.as_mut().unwrap()
    }

    /// The window `id` connects. `before` is the name that it knows.
    async fn enter(&mut self, id: usize, conversation: usize, before: Option<&str>) -> String {
        let (process, held) = (format!("window {id}"), self.model.held(id));
        let last = self.store().processes().await.unwrap().into_iter();
        let own: Vec<_> = last
            .filter(|(name, its)| *its == process && !held.contains(name))
            .map(|(name, _)| name)
            .collect();
        let before = before.map(name);
        let comer = Comer {
            before: before.as_ref(),
            conversation: Some(CONVERSATIONS[conversation]),
            own: &own,
            process: Some(&process),
            held: &held,
            ended: Some("ended"),
            ..Comer::default()
        };
        let entered = self.store().enter_as(Path::new(FOLDER), &comer).await;
        entered.unwrap().to_string()
    }

    async fn run(&mut self, step: Step) {
        let connected = self.model.connected();
        match step {
            Step::Starts {
                conversation,
                is_named,
            } => self.starts(conversation, is_named).await,
            Step::Ends(window) => {
                let Some(window) = pick(&self.model.windows, window) else {
                    return;
                };
                if window.is_connected {
                    let its = name(&self.model.mailboxes[&window.mailbox].name);
                    self.store().leave(&its).await.unwrap();
                    self.model.at(window.mailbox).used_at = self.model.now;
                }
                self.model.windows.retain(|it| it.id != window.id);
            }
            Step::GoesOn {
                window,
                conversation,
            } => {
                if let Some(window) = pick(&connected, window) {
                    self.goes_on(&window, conversation % CONVERSATIONS.len())
                        .await;
                }
            }
            Step::Renames { window, to } => {
                if let Some(window) = pick(&connected, window) {
                    self.renames(&window, NAMES[to % NAMES.len()]).await;
                }
            }
            Step::Closes => self.closes().await,
            Step::Mail { to } => {
                let to = NAMES[to % NAMES.len()];
                self.arrives(to, None, self.model.recipient(to)).await;
            }
            Step::Acks(which) => {
                let waiting = connected.iter().flat_map(|window| {
                    let its = &self.model.mailboxes[&window.mailbox];
                    its.waiting.iter().map(|id| (window.mailbox, *id))
                });
                if let Some((mailbox, id)) = pick(&waiting.collect::<Vec<_>>(), which) {
                    let its = name(&self.model.mailboxes[&mailbox].name);
                    let acked = self.store().ack(&its, &other(), id).await.unwrap();
                    assert_eq!(acked, Acked::Now);
                    self.model.at(mailbox).waiting.retain(|it| *it != id);
                }
            }
            Step::Asks { window, arrives } => {
                let Some(window) = pick(&connected, window) else {
                    return;
                };
                let its = self.model.mailboxes[&window.mailbox].name.clone();
                let question = message(1, &its, "api", None);
                let id = question.message().id;
                self.store().queue(&[question], DAY * 30).await.unwrap();
                if arrives {
                    self.store().accepted(&other(), id).await.unwrap();
                }
                let it = self.model.at(window.mailbox);
                it.questions.push(id);
                it.is_used = true;
                self.model.asked.push(Question {
                    id,
                    mailbox: window.mailbox,
                    name: its,
                    is_open: true,
                });
            }
            Step::QuestionEnds { which, end } => {
                let open = self.model.asked.iter().filter(|it| it.is_open);
                let Some(Question { id, mailbox, .. }) =
                    pick(&open.cloned().collect::<Vec<_>>(), which)
                else {
                    return;
                };
                let ended = self.store().ended(&other(), Receipt { id, end }).await;
                ended.unwrap();
                let mut asked = self.model.asked.iter_mut();
                asked.find(|it| it.id == id).unwrap().is_open = false;
                let it = self.model.at(mailbox);
                it.questions.retain(|it| *it != id);
                if end == End::Refused {
                    it.notices.push(id);
                }
            }
            Step::Hears(which) => {
                let notices = connected.iter().flat_map(|window| {
                    let its = &self.model.mailboxes[&window.mailbox];
                    its.notices.iter().map(|id| (window.mailbox, *id))
                });
                if let Some((mailbox, id)) = pick(&notices.collect::<Vec<_>>(), which) {
                    let its = name(&self.model.mailboxes[&mailbox].name);
                    self.store().notices(&its, usize::MAX).await.unwrap();
                    let told = self.store().told(&its, id).await.unwrap();
                    assert_eq!(told, Acked::Now);
                    self.model.at(mailbox).notices.retain(|it| *it != id);
                }
            }
            Step::Answer { which, to } => {
                if let Some(question) = pick(&self.model.asked, which) {
                    let to = to.map_or(question.name.as_str(), |to| NAMES[to % NAMES.len()]);
                    let recipient = match to == question.name {
                        true => Some(question.mailbox),
                        false => self.model.recipient(to),
                    };
                    self.arrives(to, Some(question.id), recipient).await;
                }
            }
            Step::Time(passed) => {
                let now = self.model.now + passed;
                if now > LONGEST {
                    return;
                }
                *self.time.lock().unwrap() = now;
                self.store().sweep().await.unwrap();
                self.model.now = now;
                self.model.forwards.retain(|_, (_, until)| *until > now);
                for window in connected {
                    self.model.at(window.mailbox).used_at = now;
                }
            }
            Step::Restart => {
                self.store = None;
                self.store = Some(open(&self.path, &self.time).await);
                for window in &mut self.model.windows {
                    window.is_connected = false;
                }
            }
            Step::ComesBack(window) => {
                let away = self.model.windows.iter().filter(|it| !it.is_connected);
                let Some(window) = pick(&away.cloned().collect::<Vec<_>>(), window) else {
                    return;
                };
                let before = self.model.mailboxes[&window.mailbox].name.clone();
                let entered = self
                    .enter(window.id, window.conversation, Some(&before))
                    .await;
                assert_eq!(entered, before, "it is back");
                self.model.at(window.mailbox).used_at = self.model.now;
                let mut windows = self.model.windows.iter_mut();
                let its = windows.find(|it| it.id == window.id).unwrap();
                its.is_connected = true;
            }
        }
    }

    async fn starts(&mut self, conversation: usize, is_named: bool) {
        let conversation = conversation % CONVERSATIONS.len();
        let its = self.model.owners.get(&conversation).copied();
        let is_in_use = its.is_some_and(|its| self.model.window_in(its).is_some());
        let mut windows = self.model.windows.iter();
        if is_in_use || windows.any(|it| it.conversation == conversation) {
            return;
        }
        self.model.last_window += 1;
        let id = self.model.last_window;
        let entered = self.enter(id, conversation, None).await;
        let mailbox = match its {
            Some(mailbox) => {
                self.model.opens(mailbox);
                self.model.at(mailbox).used_at = self.model.now;
                assert_eq!(entered, self.model.mailboxes[&mailbox].name, "came back");
                mailbox
            }
            None => {
                assert_eq!(entered, self.model.free_name(), "a new one");
                self.model.forwards.remove(&entered);
                let number = self.store().leads_to(&name(&entered)).await.unwrap();
                let number = number.unwrap();
                assert!(number > self.model.last, "{number} was given before");
                let new = Mailbox {
                    name: entered.clone(),
                    is_open: true,
                    used_at: self.model.now,
                    waiting: Vec::new(),
                    questions: Vec::new(),
                    notices: Vec::new(),
                    is_used: false,
                };
                self.model.last = number;
                self.model.mailboxes.insert(number, new);
                self.model.owners.insert(conversation, number);
                number
            }
        };
        if is_named {
            let (its, says) = (name(&entered), CONVERSATIONS[conversation]);
            self.store().confirms(&its, says).await.unwrap();
            self.model.named.insert(conversation);
        }
        self.model.windows.push(Window {
            id,
            conversation,
            mailbox,
            is_connected: true,
        });
    }

    async fn goes_on(&mut self, window: &Window, conversation: usize) {
        let its = self.model.owners.get(&conversation).copied();
        let its = its.filter(|its| *its != window.mailbox);
        let others = its.and_then(|its| self.model.window_in(its));
        let mut windows = self.model.windows.iter().filter(|it| it.id != window.id);
        if others.is_some() || windows.any(|it| it.conversation == conversation) {
            return;
        }
        let own = name(&self.model.mailboxes[&window.mailbox].name);
        let held = self.model.held(window.id);
        let says = CONVERSATIONS[conversation];
        let went = self.store().goes_on(&own, says, &held, "ended", true);
        let went = went.await.unwrap();
        if let Some(to) = its {
            self.model.goes_on(window, conversation, to);
            let expected = &self.model.mailboxes[&to].name;
            assert_eq!(
                went.as_ref().map(SessionName::as_str),
                Some(expected.as_str())
            );
            return;
        }
        assert_eq!(went, None, "it has no other mailbox");
        self.model.owners.insert(conversation, window.mailbox);
        self.model.named.insert(conversation);
        let mut windows = self.model.windows.iter_mut();
        let its = windows.find(|it| it.id == window.id).unwrap();
        its.conversation = conversation;
    }

    async fn renames(&mut self, window: &Window, to: &str) {
        let from = self.model.mailboxes[&window.mailbox].name.clone();
        let renamed = self.store().rename(&name(&from), &name(to)).await.unwrap();
        let is_free = from == to || self.model.may_take(window.mailbox, to);
        let expected = if is_free {
            Renamed::Done
        } else {
            Renamed::Taken
        };
        assert_eq!(renamed, expected, "{from} to {to}");
        if is_free && from != to {
            let until = self.model.now + WEEK;
            self.model.forwards.remove(to);
            self.model.forwards.insert(from, (window.mailbox, until));
            to.clone_into(&mut self.model.at(window.mailbox).name);
        }
    }

    async fn closes(&mut self) {
        let open = self.model.mailboxes.iter().filter(|(_, it)| it.is_open);
        let ended = open.filter(|(number, _)| self.model.window_in(**number).is_none());
        let ended: Vec<_> = ended
            .map(|(number, it)| (*number, name(&it.name), it.is_empty()))
            .collect();
        let names: Vec<_> = ended.iter().map(|(_, name, _)| name.clone()).collect();
        let closed = self.store().close_empty(&names).await.unwrap();
        let empty = ended.iter().filter(|(.., is_empty)| *is_empty);
        let empty: Vec<_> = empty.map(|(number, ..)| *number).collect();
        assert_eq!(closed, empty.len(), "of {names:?}");
        for number in empty {
            self.model.at(number).is_open = false;
        }
    }

    async fn arrives(&mut self, to: &str, answers: Option<MessageId>, recipient: Option<i64>) {
        let message = message(2, "api", to, answers);
        let received = self.store().handed(&message, DAY * 30, &LIMITS).await;
        let expected = match recipient {
            Some(mailbox) => {
                self.model.opens(mailbox);
                let it = self.model.at(mailbox);
                it.waiting.push(message.message().id);
                it.is_used = true;
                Received::Accepted
            }
            None => Received::Refused(Refusal::UnknownRecipient),
        };
        assert_eq!(received.unwrap(), expected, "to {to}");
    }

    async fn check(&self) {
        let (model, store) = (&self.model, self.store.as_ref().unwrap());
        let own = key(1).machine_key();
        let loads = store.unended(&own).await.unwrap().mailboxes;
        let mut expected = Vec::new();
        for (number, it) in &model.mailboxes {
            let its = name(&it.name);
            if it.is_open {
                let window = model.window_in(*number);
                expected.push((its.clone(), window.is_some_and(|it| it.is_connected)));
                assert_eq!(store.leads_to(&its).await.unwrap(), Some(*number), "{its}");
                let load = loads.iter().find(|load| load.name == its).unwrap();
                assert_eq!(load.waiting, it.waiting.len(), "waiting in {its}");
            } else {
                assert!(it.is_empty(), "{number} is closed with something in it");
                assert!(store.closed_for(&its).await.unwrap().is_some());
            }
            for id in &it.waiting {
                let lies_in = store.lies_in(&other(), *id).await.unwrap();
                assert_eq!(lies_in.as_ref(), Some(&its));
            }
        }
        expected.sort();
        let mut all = store.mailboxes().await.unwrap();
        all.sort();
        assert_eq!(all, expected);
        for (conversation, number) in &model.owners {
            let conversation = CONVERSATIONS[*conversation];
            let its = store.mailbox_of(Path::new(FOLDER), conversation).await;
            assert_eq!(its.unwrap(), Some(*number), "of {conversation}");
        }
        for to in NAMES {
            let goes_to = store.goes_to(&name(to), &other(), None).await;
            assert_eq!(goes_to.unwrap(), model.recipient(to), "mail to {to}");
        }
        for it in &model.asked {
            let goes_to = store.goes_to(&name(&it.name), &other(), Some(it.id)).await;
            assert_eq!(goes_to.unwrap(), Some(it.mailbox), "answers to {}", it.name);
        }
    }
}

/// Few by default: this runs before every push.
fn cases() -> u32 {
    let cases = std::env::var("PROPTEST_CASES").ok();
    cases.and_then(|cases| cases.parse().ok()).unwrap_or(32)
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(
            "proptest-regressions/closing.txt",
        ))),
        max_shrink_iters: 2000,
        ..ProptestConfig::with_cases(cases())
    })]

    #[test]
    fn every_name_conversation_and_answer_leads_to_the_mailbox_that_it_should(
        steps in prop::collection::vec(step(), 1..80),
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(async {
            let mut walk = Walk::new().await;
            for step in steps {
                walk.run(step).await;
                walk.check().await;
            }
        });
    }
}
