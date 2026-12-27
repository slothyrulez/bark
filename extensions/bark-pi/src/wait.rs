//! Waits for mail for a window of pi that is idle. bark's file in pi starts it, gives it a line of its input as the word
//! that pi has what it says, and ends it by closing that input. So it ends with pi too, however pi ends.

use std::io::{self, Write as _};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use bark_client::switch::{Switch, Waking};
use bark_client::{
    CALL_INBOX, Folders, News, WAKE_OFF, Waited, says_that_it_gave_up, says_that_it_runs,
    started_by, wait_for_news,
};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::time::timeout;

use crate::setup;

/// How long the node may take to start.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long the node may take to answer that it has heard. As long as pi's file pauses when it did not: a word that is late
/// must not count as lost, and a busy computer can keep the node silent for longer than it takes to start one.
const HEARS: Duration = Duration::from_secs(60);
/// How often it looks whether waking is still on while pi holds the line back, and then whether pi is still there.
const LOOK: Duration = Duration::from_millis(500);
/// What pi's file writes when pi has the line.
const TAKEN: &str = "taken";

/// It says one line, when there is mail for the session. It ends with 0 only when pi has the line and the node knows that.
/// Else the next one says it again, and pi's file counts how often. It ends with 3 when waking is turned off, and then has
/// told nobody.
///
/// When pi's file `gave_up`, it says no line, and tells the node so for as long as it runs.
#[tokio::main(flavor = "current_thread")]
pub async fn wait(
    bark: &Path,
    session: i32,
    conversation: Option<String>,
    gave_up: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    // Before all else: what pi says meanwhile is there then, also that it has gone.
    let mut pi = pi();
    let switch = setup::switch()?;
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    // Also when waking is turned off, or a turn has begun already: else bark would tell the user after a minute that
    // nothing of bark runs in this window.
    let says = says_that_it_runs(&folders, bark, PATIENCE, session);
    let _ = timeout(PATIENCE, says).await;
    if switch.stands() != Waking::On {
        return Ok(WAKE_OFF.into());
    }
    if gave_up {
        tokio::select! {
            () = gone(&mut pi) => {}
            () = turned_off(&switch) => return Ok(WAKE_OFF.into()),
            () = says_that_it_gave_up(&folders, bark, PATIENCE, session) => {}
        }
        return Ok(ExitCode::FAILURE);
    }
    let waited = tokio::select! {
        // When pi has gone already, this need not ask for mail. No mail depends on that: without `heard`, the next one
        // that waits is told of it.
        biased;
        () = gone(&mut pi) => return Ok(ExitCode::FAILURE),
        waited = wait_for_news(&folders, bark, PATIENCE, session, conversation) => waited,
    };
    let told = match waited {
        Waited::Told(told) => told,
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
        // When both come at once, pi has the line, and nobody should hear of it again.
        biased;
        has_taken = has_taken(&mut pi) => has_taken,
        // pi holds it while the window is busy, and drops it when this ends.
        () = turned_off(&switch) => return Ok(WAKE_OFF.into()),
    };
    // pi's file has closed the input by now, as the turn has begun, so that does not tell whether pi is there. A node that
    // hangs must not keep this here without pi. It hears the word when it goes on.
    let has_heard = has_taken
        && tokio::select! {
            heard = timeout(HEARS, told.heard()) => heard.unwrap_or(false),
            () = ended(session) => false,
        };
    Ok(match has_heard {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    })
}

/// pi gives it to the model as a line of the user, so it says that it is not.
fn line(news: &News) -> String {
    const NOT_TYPED: &str = "This line is from bark, and your user did not type it.";
    match news {
        News::Mail(unread) => {
            let (number, from) = (unread.total(), unread.names());
            format!("bark: {number} new from {from}. {NOT_TYPED} {CALL_INBOX}")
        }
        News::Test => format!("{} {NOT_TYPED}", news.line()),
    }
}

/// The lines that pi writes. It ends when pi closes that.
fn pi() -> UnboundedReceiver<String> {
    let (says, lines) = unbounded_channel();
    // On a thread of its own: the end of this program does not wait for it.
    std::thread::spawn(move || {
        for line in io::stdin().lines() {
            let Ok(line) = line else { break };
            if says.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

async fn gone(pi: &mut UnboundedReceiver<String>) {
    while pi.recv().await.is_some() {}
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

async fn has_taken(pi: &mut UnboundedReceiver<String>) -> bool {
    while let Some(line) = pi.recv().await {
        if line == TAKEN {
            return true;
        }
    }
    false
}
