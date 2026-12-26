//! What became of a message that the session sent, when it asks for one.

use bark_node::{
    Client, ClientError, Folders, LOGGED, MessageId, Reason, Reply, Request, SessionName, Status,
    Step, Track,
};

use super::Failure;
use super::tools::{ENDED_HERE, ENDED_THERE};
use crate::words::{ago, refused};

/// Over a connection of its own: the node answers these only on one that has no mailbox. `None` if no
/// mailbox has this name any more.
pub async fn look_up(
    folders: &Folders,
    name: &SessionName,
    id: MessageId,
) -> Result<Option<String>, String> {
    let undone = |error| Failure::Undone(error).to_string();
    let mut node = Client::connect(folders).await.map_err(undone)?;
    let status = match node.ask(&Request::Status).await.map_err(undone)? {
        Reply::Status(status) => status,
        other => return Err(undone(no_answer(other))),
    };
    let own = status.mailboxes.iter().find(|(load, _)| load.name == *name);
    let Some((own, _)) = own else {
        return Ok(None);
    };
    let Some(mailbox) = own.mailbox else {
        return Err(Failure::Older { asked: false }.to_string());
    };
    // Another machine may use the same id for a message of its own.
    let log = Request::Log {
        id: Some(id),
        at_most: LOGGED,
    };
    let tracks = match node.ask(&log).await.map_err(undone)? {
        Reply::Log(tracks) => tracks,
        other => return Err(undone(no_answer(other))),
    };
    let sent = tracks
        .iter()
        .find(|track| track.from_mailbox == Some(mailbox));
    // The same for a message of another session, so that nobody hears that there is one.
    match sent {
        Some(track) => Ok(Some(became(track, &status))),
        None => Err(format!(
            "{id}: no message of yours has this id, or it ended more than 30 days ago."
        )),
    }
}

fn no_answer(reply: Reply) -> ClientError {
    match reply {
        Reply::Failed(why) => ClientError::Refused(why),
        _ => ClientError::OtherVersion,
    }
}

fn became(track: &Track, status: &Status) -> String {
    let is_here = track.to_machine == status.machine;
    let machine = status.machines.iter().find(|it| it.key == track.to_machine);
    let to = match machine {
        _ if is_here => track.to.to_string(),
        Some(machine) => format!("{}@{}", track.to, machine.label),
        None => format!("{} on a machine that is not paired any more", track.to),
    };
    let (at, step) = track.steps.last().copied().unwrap_or((0, Step::Queued));
    let when = ago(at.try_into().unwrap_or_default());
    let had = |step| track.steps.iter().any(|(_, it)| *it == step);
    let what = match step {
        Step::Queued | Step::Arrived | Step::HeldBack(_) => waits(track, step, status),
        Step::Delivered if is_here => format!("delivered {when}, not listed yet"),
        Step::Delivered => format!(
            "delivered {when}. bark has not heard that it ended. Whether it was listed, only its \
             machine knows"
        ),
        Step::Listed => format!("listed {when}, not ended yet"),
        Step::Acked if is_here => format!("ended {when}, by an `ack` or an answer"),
        // The time is the one when this machine heard of it.
        Step::Acked => format!("bark heard {when} that it ended, by an `ack` or an answer"),
        Step::Expired => {
            let before = match (had(Step::Listed), had(Step::Delivered)) {
                (true, _) => "It had been listed",
                (false, true) if is_here => "It was never listed",
                (false, true) => {
                    "It had been delivered. Whether it was listed, only its machine knows"
                }
                (false, false) if is_here => "It had not been delivered",
                (false, false) => "As far as bark knows, it had not been delivered",
            };
            format!("its time ran out {when}. {before}")
        }
        Step::Refused(Some(Reason::Unpaired)) => {
            let how = match had(Step::Delivered) {
                true => ENDED_THERE,
                false => ENDED_HERE,
            };
            format!("{when}, {how}")
        }
        // Its machine had taken it, and said so later.
        Step::Refused(None) if !is_here => {
            format!("bark heard {when} that it was refused, {}", refused(None))
        }
        Step::Refused(why) => format!("refused {when}, {}", refused(why)),
    };
    format!("{to}: {what}")
}

fn waits(track: &Track, step: Step, status: &Status) -> String {
    let mut machines = status.machines.iter();
    let away = machines.find(|it| it.key == track.to_machine && !it.is_connected);
    match (away, track.behind, step) {
        (Some(machine), ..) => {
            format!("waits, because {} is not connected now", machine.label)
        }
        (None, Some(why), _) => {
            format!("waits behind an earlier one: {}", refused(Some(why.into())))
        }
        (None, None, Step::HeldBack(why)) => {
            format!("waits, {}, bark keeps trying", refused(Some(why.into())))
        }
        (None, None, _) => "waits, bark keeps trying".into(),
    }
}
