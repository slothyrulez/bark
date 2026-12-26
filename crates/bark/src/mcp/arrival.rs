//! What became of a message a moment after it was sent, and who is not there to see it.

use std::collections::HashSet;
use std::time::Duration;

use bark_node::{
    Client, ClientError, Folders, MachineName, MessageId, Outcome, Reply, Request, Sent,
    SessionAddress, Step,
};
use tokio::time::{sleep, timeout};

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
    let mut absent = Absent::default();
    let here = to.iter().filter(|(name, _)| name.machine.is_none());
    let here: Vec<_> = here.map(|(_, id)| *id).collect();
    let open: Vec<_> = to
        .iter()
        .zip(outcomes)
        .filter_map(|((name, _), outcome)| Some((name.machine.as_ref()?, outcome)))
        .filter(|(_, outcome)| is_open(outcome))
        .collect();
    if !here.is_empty()
        && let Ok(Ok(Reply::Ended { messages, .. })) = timeout(PATIENCE, ended(folders, here)).await
    {
        absent.closed.extend(messages);
    }
    if !open.is_empty() {
        let _ = timeout(PATIENCE, watch(folders, open, &mut absent)).await;
    }
    absent
}

/// Which sessions have ended, and which of these messages wait for one of them. An older node does not know the
/// question. Over a connection of its own, as below.
pub async fn ended(folders: &Folders, sent: Vec<MessageId>) -> Result<Reply, ClientError> {
    let mut node = Client::connect(folders).await?;
    node.ask(&Request::Ended(sent)).await
}

fn is_open(outcome: &Outcome) -> bool {
    outcome.state == Sent::Queued && outcome.reason.is_none()
}

/// Over a connection of its own: that of the session may have something to tell the agent.
async fn watch(
    folders: &Folders,
    mut open: Vec<(&MachineName, &mut Outcome)>,
    absent: &mut Absent,
) -> Result<(), ClientError> {
    let mut node = Client::connect(folders).await?;
    let Reply::Status(status) = node.ask(&Request::Status).await? else {
        return Ok(());
    };
    let machines = status.machines.into_iter();
    let machines = machines.filter(|it| !it.is_connected);
    absent.machines.extend(machines.map(|it| it.label));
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
        open.retain(|(machine, outcome)| is_open(outcome) && !absent.machines.contains(*machine));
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
