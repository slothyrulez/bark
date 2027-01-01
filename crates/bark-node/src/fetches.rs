//! The messages whose files this machine fetches now, at most one from each other machine. The bytes flow beside the
//! node, and it hears how that ended.
//!
//! One goes this way: `Files` begins with it, its pieces are fetched, `Files` looks at all of it once more, the node
//! puts it in its place and the store keeps the message, `Files` settles it, and only then the other machine hears that
//! it is here. It waits here all the time, and only here: when the node ends, the other machine offers it again.

use std::collections::{HashMap, VecDeque};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use bark_files::{Fault, Fetch, Next, Refusal as Refused};
use bark_link::{Fetching, LinkError, Run};
use bark_proto::{Frame, MachineKey, MessageId, Refusal, Verified};
use tokio::sync::oneshot;
use tokio::task::{Id, JoinSet, spawn_blocking};
use tokio::time::{Instant, sleep, timeout};

/// How many questions are on their way. Without that each small file would cost a way there and back.
const QUESTIONS: usize = 16;

/// The link is gone, or the node does not know yet that there is a new one.
const NO_LINK: Duration = Duration::from_secs(1);

/// Before this the same message is not looked at again: each time, all that is there would be read.
const REST: Duration = Duration::from_secs(60);

/// How often a message is fetched whose files are not right any more at the end. After that it rests for longer: a disk
/// that damages them each time would fetch them for days.
const TRIES: u32 = 3;
const LONG_REST: Duration = Duration::from_secs(60 * 60);

/// With so many messages at rest, a machine rests with all it has.
const RESTING: usize = 64;

/// How long the node waits at its end for what is being written.
const LAST: Duration = Duration::from_secs(5);

/// One fetch, so that what comes late of another one is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Which {
    pub from: MachineKey,
    pub id: MessageId,
    number: u64,
}

/// Files on their way in. As long as this is there, nobody else gets the room for what is missing.
pub struct Flow {
    pub fetch: Fetch,
    pub missing: Arc<AtomicU64>,
}

/// How the pieces of a message came in.
pub enum Ended {
    /// All are there.
    Whole(Box<Flow>),
    /// The connection ended, or there was none.
    Broke(Box<Flow>),
    /// They cannot be taken.
    Refused(Refused),
    /// The other machine does not give them any more, the time of the message is over, or nobody wants it any more.
    Over,
    /// A fault of bark. The message is not known here any more.
    BrokeOff,
}

/// Why the files of a message are not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unable {
    /// Others flow from that machine.
    OneAtATime,
    /// Or something else that is over some time.
    NoRoom,
    TooLarge,
    /// They are not any more what the message says. Its sender's own machine says this.
    Changed,
    /// Names that are not allowed, or files that are not those of the message.
    Bad,
}

impl Unable {
    pub fn of(fault: Fault) -> Self {
        match fault {
            Fault::TooLarge { .. }
            | Fault::TooMany { .. }
            | Fault::TooManyFolders { .. }
            | Fault::LongNames { .. } => Self::TooLarge,
            Fault::NoRoom
            | Fault::Unwritable(_)
            | Fault::Unreadable(_)
            | Fault::Changed
            | Fault::TwoDisks => Self::NoRoom,
            Fault::Busy => Self::OneAtATime,
            _ => Self::Bad,
        }
    }

    pub fn is_for_good(self) -> bool {
        matches!(self, Self::TooLarge | Self::Changed | Self::Bad)
    }

    /// `bark/4` has no words of its own for these, and no machine that speaks it sends files. They come with `bark/5`.
    pub fn word(self) -> Refusal {
        match self {
            Self::OneAtATime | Self::NoRoom => Refusal::MailboxFull,
            Self::TooLarge | Self::Changed | Self::Bad => Refusal::TooLarge,
        }
    }
}

pub struct One {
    pub which: Which,
    pub message: Verified,
    /// When it is over.
    pub until: SystemTime,
    /// To be said once it is settled.
    pub answer: Option<Frame>,
    tries: u32,
    task: Option<Id>,
    /// The pieces stop when this is dropped.
    stop: Option<oneshot::Sender<()>>,
}

impl One {
    /// None when it is over.
    pub fn left(&self) -> Option<Duration> {
        let left = self.until.duration_since(SystemTime::now()).ok();
        left.filter(|left| !left.is_zero())
    }

    /// Whether it may be fetched from the beginning once more.
    pub fn tries_again(&mut self) -> bool {
        self.tries += 1;
        self.tries < TRIES
    }
}

#[derive(Default)]
pub struct Fetches {
    all: HashMap<MachineKey, One>,
    tasks: JoinSet<(Which, Ended)>,
    count: u64,
    /// Those that there was no room for, and until when.
    resting: HashMap<MachineKey, HashMap<MessageId, Instant>>,
    rests: Rests,
}

/// How long a message rests that there was no room for, and one that was damaged each time.
struct Rests(Duration, Duration);

impl Default for Rests {
    fn default() -> Self {
        Self(REST, LONG_REST)
    }
}

impl Fetches {
    pub fn add(&mut self, from: MachineKey, message: Verified, until: SystemTime) -> Which {
        self.count += 1;
        let which = Which {
            from,
            id: message.message().id,
            number: self.count,
        };
        let one = One {
            which,
            message,
            until,
            answer: None,
            tries: 0,
            task: None,
            stop: None,
        };
        self.all.insert(from, one);
        which
    }

    /// The message whose files come from that machine now.
    pub fn from(&self, machine: &MachineKey) -> Option<MessageId> {
        self.all.get(machine).map(|one| one.which.id)
    }

    /// None if nobody wants it any more.
    pub fn get(&mut self, which: Which) -> Option<&mut One> {
        self.all
            .get_mut(&which.from)
            .filter(|one| one.which == which)
    }

    pub fn remove(&mut self, which: Which) -> Option<One> {
        self.get(which)?;
        self.all.remove(&which.from)
    }

    /// What to say of a message that is settled now, if that machine waits for it.
    pub fn answer(&mut self, machine: &MachineKey, id: MessageId) -> Option<Frame> {
        let one = self.all.get_mut(machine).filter(|one| one.which.id == id)?;
        let answer = one.answer.take()?;
        self.all.remove(machine);
        Some(answer)
    }

    /// What flows from that machine stops.
    pub fn stop(&mut self, machine: &MachineKey) {
        self.all.remove(machine);
        self.resting.remove(machine);
    }

    /// Those that wait for `Files`, which has lost one of them. Nobody knows which.
    pub fn lost(&mut self) -> Vec<MachineKey> {
        let lost = self.all.extract_if(|_, one| one.task.is_none());
        lost.map(|(machine, _)| machine).collect()
    }

    /// For tests.
    pub fn rests_for(&mut self, short: Duration, long: Duration) {
        self.rests = Rests(short, long);
    }

    /// There was no room for it, or this disk damages it.
    pub fn rests(&mut self, one: &One) {
        let rest = match one.tries < TRIES {
            true => self.rests.0,
            false => self.rests.1,
        };
        // Nobody offers it after its time.
        let rest = rest.min(one.left().unwrap_or_default());
        let resting = self.resting.entry(one.which.from).or_default();
        resting.insert(one.which.id, Instant::now() + rest);
    }

    pub fn is_resting(&mut self, machine: &MachineKey, id: MessageId) -> bool {
        let Some(resting) = self.resting.get_mut(machine) else {
            return false;
        };
        let now = Instant::now();
        resting.retain(|_, until| now < *until);
        resting.contains_key(&id) || resting.len() >= RESTING
    }

    /// Fetches what is missing, over the connection that `dial` makes.
    pub fn flows(
        &mut self,
        which: Which,
        dial: impl Future<Output = Result<Fetching, LinkError>> + Send + 'static,
        flow: Box<Flow>,
        left: Duration,
    ) {
        let (stop, stopped) = oneshot::channel::<()>();
        let task = self.tasks.spawn(async move {
            let over = async {
                let _ = timeout(left, stopped).await;
            };
            (which, fetched(dial, flow, over).await)
        });
        if let Some(one) = self.get(which) {
            one.task = Some(task.id());
            one.stop = Some(stop);
        }
    }

    pub async fn next(&mut self) -> (Option<Which>, Ended) {
        let Some(ended) = self.tasks.join_next_with_id().await else {
            return std::future::pending().await;
        };
        match ended {
            Ok((_, (which, ended))) => {
                if let Some(one) = self.get(which) {
                    (one.task, one.stop) = (None, None);
                }
                (Some(which), ended)
            }
            Err(error) => {
                let mut all = self.all.values();
                let its = all.find(|one| one.task == Some(error.id()));
                let which = its.map(|one| one.which);
                if let Some(which) = which {
                    self.remove(which);
                }
                (which, Ended::BrokeOff)
            }
        }
    }

    /// Nothing is written any more after this.
    pub async fn end(mut self) {
        self.all.clear();
        let written = async { while self.tasks.join_next().await.is_some() {} };
        let _ = timeout(LAST, written).await;
    }
}

/// It never ends while a piece is being written: then the files would still be held.
async fn fetched(
    dial: impl Future<Output = Result<Fetching, LinkError>>,
    mut flow: Box<Flow>,
    over: impl Future<Output = ()>,
) -> Ended {
    let mut over = pin!(over);
    flow.fetch.ask_again();
    let dialled = tokio::select! {
        () = &mut over => return Ended::Over,
        dialled = dial => dialled,
    };
    let mut line = match dialled {
        Ok(line) => line,
        Err(why) => {
            if matches!(why, LinkError::Lost) {
                tokio::select! {
                    () = &mut over => return Ended::Over,
                    () = sleep(NO_LINK) => {}
                }
            }
            return Ended::Broke(flow);
        }
    };
    let mut asked = VecDeque::<Run>::new();
    loop {
        while asked.len() < QUESTIONS {
            let Next::Ask(run) = flow.fetch.next() else {
                break;
            };
            let run = Run {
                file: run.file,
                first: run.first,
                pieces: run.pieces,
            };
            let said = tokio::select! {
                () = &mut over => return Ended::Over,
                said = line.ask(run) => said,
            };
            if said.is_err() {
                return Ended::Broke(flow);
            }
            asked.push_back(run);
        }
        let Some(run) = asked.front_mut() else {
            // Before all is looked at once more: else the other machine would wait for that.
            line.done();
            return Ended::Whole(flow);
        };
        let (file, number) = (run.file, run.first);
        run.first += 1;
        run.pieces -= 1;
        if run.pieces == 0 {
            asked.pop_front();
        }
        let Some(length) = flow.fetch.length(file, number) else {
            return Ended::Broke(flow);
        };
        let piece = tokio::select! {
            () = &mut over => return Ended::Over,
            piece = line.piece(length) => piece,
        };
        let piece = match piece {
            Ok(Ok(piece)) => piece,
            Ok(Err(_)) => return Ended::Over,
            Err(_) => return Ended::Broke(flow),
        };
        let put = spawn_blocking(move || {
            let put = flow.fetch.put(file, number, &piece);
            flow.missing.store(flow.fetch.missing(), Ordering::Relaxed);
            (flow, put)
        });
        let put = put.await.expect("no piece makes it panic");
        flow = put.0;
        if let Err(refusal) = put.1 {
            return Ended::Refused(refusal);
        }
    }
}
