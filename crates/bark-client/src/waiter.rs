//! Waits for mail for an idle session, as a program of its own: `bark-<agent> wait`. Whatever starts it gives it a line of
//! its input as the word that the session has what it says, and ends it by closing that input. So it ends with the agent
//! program too, however that ends.

use std::error::Error;
use std::io::{self, BufRead as _, Write as _};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

use crate::switch::{Switch, Waking};
use crate::{
    Folders, News, WAKE_OFF, Waited, says_that_it_gave_up, says_that_it_runs, started_by,
    wait_for_news,
};

/// How long the node may take to start, and to answer.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long the node may take to hear that the session has the line. A late word is not a lost one.
pub(crate) const HEARS: Duration = Duration::from_secs(60);
/// How often it looks whether waking is still on while the line is held back.
const LOOK: Duration = Duration::from_millis(500);
/// The word that the session has the line.
pub const TAKEN: &str = "taken";

/// Whose mail it waits for, and what it says then.
pub struct Waits {
    /// Whether it may.
    pub switch: Switch,
    /// The process of the session, which must have started this one.
    pub session: i32,
    pub conversation: Option<String>,
    /// Its starter has given up. Then it says no line, and tells the node so for as long as it runs.
    pub gave_up: bool,
    /// One line, with everything that an agent has to know of it: it may never have heard of bark.
    pub line: fn(&News) -> String,
}

/// It says one line, when there is mail for the session. It ends with 0 only when the session has the line and the node knows
/// that. Else the next one says it again, and whoever starts them counts how often. It ends with 3 when waking is turned off,
/// and then has told nobody.
#[tokio::main(flavor = "current_thread")]
pub async fn waits(bark: &Path, its: Waits) -> Result<ExitCode, Box<dyn Error>> {
    let Waits {
        switch,
        session,
        conversation,
        gave_up,
        line,
    } = its;
    // Before all else: what its starter says meanwhile is there then, also that it has gone.
    let mut words = words();
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    // Also when waking is turned off, or a turn has begun already: else bark would tell the user after a minute that
    // nothing of bark runs in this session.
    let says = says_that_it_runs(&folders, bark, PATIENCE, session);
    let _ = timeout(PATIENCE, says).await;
    if switch.stands() != Waking::On {
        return Ok(WAKE_OFF.into());
    }
    if gave_up {
        tokio::select! {
            () = gone(&mut words) => {}
            () = turned_off(&switch) => return Ok(WAKE_OFF.into()),
            () = says_that_it_gave_up(&folders, bark, PATIENCE, session) => {}
        }
        return Ok(ExitCode::FAILURE);
    }
    let waited = tokio::select! {
        // When its starter has gone already, this need not ask for mail. No mail depends on that: without `heard`, the
        // next one that waits is told of it.
        biased;
        () = gone(&mut words) => return Ok(ExitCode::FAILURE),
        waited = wait_for_news(&folders, bark, PATIENCE, session, conversation) => waited,
    };
    let told = match waited {
        Waited::Told(told) => *told,
        Waited::Replaced => return Ok(ExitCode::FAILURE),
        Waited::Orphan => {
            return Err("the session did not start this program, or has ended".into());
        }
    };
    // It may have waited for days.
    if switch.stands() != Waking::On {
        return Ok(WAKE_OFF.into());
    }
    let mut out = io::stdout();
    writeln!(out, "{}", line(&told.news))?;
    out.flush()?;
    // Without the word nobody was told, and the next one that waits hears of it again.
    let has_taken = tokio::select! {
        // When both come at once, the session has the line, and nobody should hear of it again.
        biased;
        has_taken = has_taken(&mut words) => has_taken,
        // It is held while the session is busy, and dropped when this ends.
        () = turned_off(&switch) => return Ok(WAKE_OFF.into()),
    };
    let has_heard = has_taken
        && tokio::select! {
            heard = timeout(HEARS, told.heard()) => heard.unwrap_or(false),
            // The input may be closed by now, and says nothing any more.
            () = ended(session) => false,
        };
    Ok(match has_heard {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

/// The lines of the input. It ends when that is closed.
pub(crate) fn words() -> UnboundedReceiver<String> {
    let (says, lines) = unbounded_channel();
    // On a thread of its own: the end of this program does not wait for it.
    std::thread::spawn(move || {
        for line in io::stdin().lock().split(b'\n') {
            let Ok(line) = line else { break };
            // What is no text is nothing that anybody here knows.
            let Ok(line) = String::from_utf8(line) else {
                continue;
            };
            if says.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

async fn gone(words: &mut UnboundedReceiver<String>) {
    while words.recv().await.is_some() {}
}

async fn ended(session: i32) {
    while started_by(session) {
        tokio::time::sleep(LOOK).await;
    }
}

async fn turned_off(switch: &Switch) {
    while switch.stands() == Waking::On {
        tokio::time::sleep(LOOK).await;
    }
}

async fn has_taken(words: &mut UnboundedReceiver<String>) -> bool {
    while let Some(line) = words.recv().await {
        if line == TAKEN {
            return true;
        }
    }
    false
}
