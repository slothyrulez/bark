//! The sessions that asked who there is, and wait until the paired machines have said it.

use std::time::Duration;

use bark_proto::{MachineKey, MachineName};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::{Elsewhere, Reply};

/// How long it waits for the other machines.
const PATIENCE: Duration = Duration::from_secs(1);

pub struct Asked {
    pub reply: oneshot::Sender<Reply>,
    /// One that is asked counts as silent until it answers.
    pub machines: Vec<(MachineKey, MachineName, Elsewhere)>,
}

impl Asked {
    fn waits_for(&self, machine: &MachineKey) -> bool {
        let mut machines = self.machines.iter();
        machines.any(|(key, _, said)| key == machine && *said == Elsewhere::Silent)
    }

    fn is_done(&self) -> bool {
        let mut machines = self.machines.iter();
        machines.all(|(_, _, said)| *said != Elsewhere::Silent)
    }

    fn end(self) {
        let machines = self.machines.into_iter();
        // Nobody may be there any more.
        let _ = self.reply.send(Reply::Elsewhere(
            machines.map(|(_, label, said)| (label, said)).collect(),
        ));
    }
}

/// The oldest first.
#[derive(Default)]
pub struct Asking(Vec<(Instant, Asked)>);

impl Asking {
    /// Whether a machine was asked and has not answered yet. Then its answer is for the next one too.
    pub fn waits_for(&self, machine: &MachineKey) -> bool {
        self.0.iter().any(|(_, asked)| asked.waits_for(machine))
    }

    pub fn add(&mut self, asked: Asked) {
        match asked.is_done() {
            true => asked.end(),
            false => self.0.push((Instant::now() + PATIENCE, asked)),
        }
    }

    /// Changes nothing if nobody asked.
    pub fn heard(&mut self, machine: &MachineKey, sessions: &Elsewhere) {
        for (_, asked) in &mut self.0 {
            for (key, _, said) in &mut asked.machines {
                if key == machine && *said == Elsewhere::Silent {
                    *said = sessions.clone();
                }
            }
        }
        self.end(|_, asked| asked.is_done());
    }

    /// When the first one has waited long enough.
    pub fn until(&self) -> Option<Instant> {
        self.0.first().map(|(until, _)| *until)
    }

    pub fn end_overdue(&mut self) {
        let now = Instant::now();
        self.end(|until, _| until <= now);
    }

    fn end(&mut self, is_over: impl Fn(Instant, &Asked) -> bool) {
        for (_, asked) in self
            .0
            .extract_if(.., |(until, asked)| is_over(*until, asked))
        {
            asked.end();
        }
    }
}
