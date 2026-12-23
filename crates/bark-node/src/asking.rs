//! What needs to know which sessions the paired machines have, and waits until they have said it.

use std::time::Duration;

use bark_proto::{ContentType, MachineKey, MachineName, MessageId, Text};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::{Elsewhere, Reply};

/// How long it waits for the other machines.
const PATIENCE: Duration = Duration::from_secs(1);

/// Somebody who asked who is there.
pub enum What {
    Who(oneshot::Sender<Reply>),
    ToAll(ToAll),
}

/// A message that goes to all who are there.
pub struct ToAll {
    /// The connection of the session that sends it.
    pub number: u64,
    pub id: MessageId,
    pub text: Text,
    pub content_type: Option<ContentType>,
    pub reply: oneshot::Sender<Reply>,
}

pub struct Asked {
    pub what: What,
    pub machines: Vec<Other>,
}

/// A paired machine, and what it said.
pub struct Other {
    pub machine: MachineKey,
    pub label: MachineName,
    /// One that is asked counts as silent until it answers.
    pub said: Elsewhere,
    /// It had only just connected when it answered.
    pub is_new: bool,
}

impl Asked {
    fn waits_for(&self, machine: &MachineKey) -> bool {
        let mut machines = self.machines.iter();
        machines.any(|it| it.machine == *machine && it.said == Elsewhere::Silent)
    }

    fn is_done(&self) -> bool {
        let mut machines = self.machines.iter();
        machines.all(|it| it.said != Elsewhere::Silent)
    }
}

/// The oldest first. Each step returns those that need not wait any longer.
#[derive(Default)]
pub struct Asking(Vec<(Instant, Asked)>);

impl Asking {
    /// Whether a machine was asked and has not answered yet. Then its answer is for the next one too.
    pub fn waits_for(&self, machine: &MachineKey) -> bool {
        self.0.iter().any(|(_, asked)| asked.waits_for(machine))
    }

    #[must_use]
    pub fn add(&mut self, asked: Asked) -> Vec<Asked> {
        self.0.push((Instant::now() + PATIENCE, asked));
        self.take(|_, asked| asked.is_done())
    }

    /// Changes nothing if nobody asked.
    #[must_use]
    pub fn heard(
        &mut self,
        machine: &MachineKey,
        sessions: &Elsewhere,
        is_new: bool,
    ) -> Vec<Asked> {
        for (_, asked) in &mut self.0 {
            for it in &mut asked.machines {
                if it.machine == *machine && it.said == Elsewhere::Silent {
                    it.said = sessions.clone();
                    it.is_new = is_new;
                }
            }
        }
        self.take(|_, asked| asked.is_done())
    }

    /// When the first one has waited long enough.
    pub fn until(&self) -> Option<Instant> {
        self.0.first().map(|(until, _)| *until)
    }

    #[must_use]
    pub fn overdue(&mut self) -> Vec<Asked> {
        let now = Instant::now();
        self.take(|until, _| until <= now)
    }

    fn take(&mut self, is_over: impl Fn(Instant, &Asked) -> bool) -> Vec<Asked> {
        let over = self
            .0
            .extract_if(.., |(until, asked)| is_over(*until, asked));
        over.map(|(_, asked)| asked).collect()
    }
}
