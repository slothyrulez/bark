//! What became of a message to another machine, a moment after it was sent.

use std::collections::HashSet;
use std::time::Duration;

use bark_node::{
    Client, ClientError, Folders, MachineName, MessageId, Outcome, Reply, Request, Sent,
    SessionAddress, Step,
};
use tokio::time::{sleep, timeout};

/// Another machine usually has a message after some milliseconds.
const PATIENCE: Duration = Duration::from_secs(1);

/// Waits a moment until the other machines have said what they did with it. Returns those that are not
/// connected now. The messages are kept already, so no error here is worth telling.
pub async fn settle(
    folders: &Folders,
    to: &[(SessionAddress, MessageId)],
    outcomes: &mut [Outcome],
) -> HashSet<MachineName> {
    let mut away = HashSet::new();
    let open: Vec<_> = to
        .iter()
        .zip(outcomes)
        .filter_map(|((name, _), outcome)| Some((name.machine.as_ref()?, outcome)))
        .filter(|(_, outcome)| is_open(outcome))
        .collect();
    if !open.is_empty() {
        let _ = timeout(PATIENCE, watch(folders, open, &mut away)).await;
    }
    away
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
    away.extend(machines.filter(|it| !it.is_connected).map(|it| it.label));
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
