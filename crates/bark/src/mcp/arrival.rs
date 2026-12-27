//! What became of a message a moment after it was sent, and who is not there to see it.

use std::collections::HashSet;
use std::time::Duration;

use bark_node::{
    Client, ClientError, Folders, MachineName, MessageId, Outcome, Reply, Request, Sent,
    SessionAddress, SessionName, Step,
};
use tokio::time::{sleep, timeout};

use super::ASIDE;

/// Another machine usually has a message after some milliseconds.
const PATIENCE: Duration = Duration::from_secs(1);

/// Of those that a message is for.
#[derive(Default)]
pub struct Absent {
    /// The machines that are not connected now.
    pub machines: HashSet<MachineName>,
    /// The messages in a mailbox on this machine whose session has ended.
    pub closed: HashSet<MessageId>,
}

/// Waits a moment until the other machines have said what they did with it. The messages are kept already, so no
/// error here is worth telling.
pub async fn settle(
    folders: &Folders,
    to: &[(SessionAddress, MessageId)],
    outcomes: &mut [Outcome],
) -> Absent {
    let here = to.iter().filter(|(name, _)| name.machine.is_none());
    let here: Vec<_> = here.map(|(_, id)| *id).collect();
    let open: Vec<_> = to
        .iter()
        .zip(outcomes)
        .filter_map(|((name, _), outcome)| Some((name.machine.as_ref()?, outcome)))
        .filter(|(_, outcome)| is_open(outcome))
        .collect();
    let closed = async {
        match here.is_empty() {
            true => Vec::new(),
            false => ended(folders, here).await.1,
        }
    };
    let mut machines = HashSet::new();
    let watched = async {
        if !open.is_empty() {
            let _ = timeout(PATIENCE, watch(folders, open, &mut machines)).await;
        }
    };
    // Both at once: a node that is slow holds up the answer only once.
    let (closed, ()) = tokio::join!(closed, watched);
    Absent {
        machines,
        closed: closed.into_iter().collect(),
    }
}

/// Which sessions have ended, and which of these messages wait for one of them. None from a node that is too old to
/// say it, or that does not say it soon. Over a connection of its own, as below.
pub async fn ended(folders: &Folders, sent: Vec<MessageId>) -> (Vec<SessionName>, Vec<MessageId>) {
    let asked = async {
        let mut node = Client::connect(folders).await?;
        node.ask(&Request::Ended(sent)).await
    };
    match timeout(ASIDE, asked).await {
        Ok(Ok(Reply::Ended { sessions, messages })) => (sessions, messages),
        _ => Default::default(),
    }
}

fn is_open(outcome: &Outcome) -> bool {
    outcome.state == Sent::Queued && outcome.reason.is_none()
}

/// Over a connection of its own: that of the session may have something to tell the agent.
async fn watch(
    folders: &Folders,
    mut open: Vec<(&MachineName, &mut Outcome)>,
    away: &mut HashSet<MachineName>,
) -> Result<(), ClientError> {
    let mut node = Client::connect(folders).await?;
    let Reply::Status(status) = node.ask(&Request::Status).await? else {
        return Ok(());
    };
    let machines = status.machines.into_iter();
    let machines = machines.filter(|it| !it.is_connected);
    away.extend(machines.map(|it| it.label));
    let mut pause = Duration::from_millis(10);
    loop {
        for (_, outcome) in &mut open {
            let log = Request::Log {
                id: Some(outcome.id),
                at_most: 1,
            };
            if let Reply::Log(tracks) = node.ask(&log).await? {
                for (_, step) in tracks.iter().flat_map(|track| &track.steps) {
                    follow(outcome, *step);
                }
            }
        }
        // One that is away is asked about once: that may have taken it just before.
        open.retain(|(machine, outcome)| is_open(outcome) && !away.contains(*machine));
        if open.is_empty() {
            return Ok(());
        }
        sleep(pause).await;
        pause = (pause * 2).min(Duration::from_millis(200));
    }
}

fn follow(outcome: &mut Outcome, step: Step) {
    (outcome.state, outcome.reason) = match step {
        Step::Delivered | Step::Listed | Step::Acked => (Sent::Delivered, None),
        Step::HeldBack(why) => (Sent::Queued, Some(why.into())),
        Step::Refused(why) => (Sent::Refused, why),
        Step::Expired => (Sent::Expired, None),
        Step::Queued | Step::Arrived => return,
    };
}
