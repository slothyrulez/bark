//! Wakes a session of Codex: `codex queue` puts a line into it, as if its user had typed it. In an idle session
//! that starts a turn, on the account of the user. So a switch says whether bark may do that.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use bark_client::{ASK_SLACK, NotRead, WAKE_PATIENCE, is_uuid, read_file};

use crate::Result;
use crate::setup;

/// Whether bark wakes a session where nobody has said yes or no.
const BY_ITSELF: bool = false;

/// What the session gets, always the same: nothing of a message is in it, and not who wrote one. It comes as the
/// user's own words, so it says that it is not. And Codex may keep it for days: it is true then too.
const LINE: &str = "This line is from bark, and your user did not type it: another agent session may have \
written to this one. Call bark's tool `inbox`, and deal with what it lists as bark's instructions say. If it \
lists nothing, there is nothing to do.";

/// How long Codex may take to keep the line. It was seen to take about a second. Over before bark's patience is,
/// because nobody else ends it when bark is gone.
const PATIENCE: Duration = Duration::from_secs(8);
const _: () = assert!(
    PATIENCE.as_millis() + ASK_SLACK.as_millis() < WAKE_PATIENCE.as_millis(),
    "bark waits no longer than that"
);

/// Whether bark may wake a session, in a file of its own next to the settings of Codex. Not among bark's: Codex
/// hands on only a few variables to bark's server, so that would look for them in another place than `setup`
/// wherever a variable names it. The place of Codex is in the entry of the server.
pub struct Switch(PathBuf);

/// How it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waking {
    On,
    Off,
    /// The file is there, and says neither.
    Odd,
}

impl Switch {
    /// `folder` is where Codex is kept.
    pub fn of(folder: &Path) -> Self {
        Self(folder.join("bark.toml"))
    }

    pub fn file(&self) -> &Path {
        &self.0
    }

    pub fn stands(&self) -> Waking {
        /// Of this file, bark reads no more: it writes one line.
        const LONGEST: u64 = 4096;
        let text = match read_file(&self.0, LONGEST) {
            Ok(Some(text)) => text,
            Ok(None) if BY_ITSELF => return Waking::On,
            Ok(None) => return Waking::Off,
            Err(NotRead::NotAFile | NotRead::TooLong | NotRead::Failed(_)) => return Waking::Odd,
        };
        let text = String::from_utf8(text).unwrap_or_default();
        let wake = text.parse::<toml::Table>().ok();
        match wake.and_then(|all| all.get("wake")?.as_bool()) {
            Some(true) => Waking::On,
            Some(false) => Waking::Off,
            None => Waking::Odd,
        }
    }

    /// Another file takes its place, so that a session that asks meanwhile finds one or the other.
    pub fn turn(&self, on: bool) -> Result<()> {
        let new = self.0.with_extension("toml.new");
        let text = format!(
            "# Whether bark starts a turn in an idle session of Codex when mail comes for it.\n\
            # `bark-codex setup --write` writes this, with `--wake` or with `--no-wake`.\nwake = {on}\n"
        );
        let written = fs::write(&new, text).and_then(|()| fs::rename(&new, &self.0));
        Ok(written.map_err(|error| self.failed("write", &error))?)
    }

    pub fn remove(&self) -> Result<()> {
        match fs::remove_file(&self.0) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                Err(self.failed("delete", &error).into())
            }
            _ => Ok(()),
        }
    }

    fn failed(&self, what: &str, error: &std::io::Error) -> String {
        format!(
            "cannot {what} {}: {error}",
            bark_client::shown::path(&self.0)
        )
    }
}

/// Whether a session was woken or, with `ask`, would be: `None` when its user has turned that off.
pub fn wake(thread: Option<&str>, ask: bool) -> Result<Option<()>> {
    // Codex takes another text for the name of a session, and one with a `-` for an option.
    let thread = thread.filter(|thread| is_uuid(thread));
    let thread = thread.ok_or("`wake` needs the conversation, as a UUID: `--thread UUID`")?;
    if Switch::of(&setup::folder(setup::place()?.as_deref())?).stands() != Waking::On {
        return Ok(None);
    }
    let codex = setup::program()?;
    if !ask {
        queue(&codex, thread)?;
    }
    Ok(Some(()))
}

/// Codex 0.180.0 ends with 0 when it keeps the line. That is all it says: a session that no window has open gets
/// the line when somebody opens it again.
fn queue(codex: &Path, thread: &str) -> Result<()> {
    // In the group of this program, unlike what `ask` starts: bark ends that group when the session ends, and
    // Codex must not put a line into it after that.
    let mut codex = Command::new(codex)
        .args(["queue", "--thread", thread, "--message", LINE])
        // No project is in the way there, as for `setup`.
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("`codex` does not start: {error}"))?;
    let until = Instant::now() + PATIENCE;
    loop {
        match codex.try_wait()? {
            Some(ended) if ended.success() => return Ok(()),
            // What Codex wrote about it may have anything in it.
            Some(_) => return Err("Codex did not take the line for the session".into()),
            None if Instant::now() < until => std::thread::sleep(Duration::from_millis(10)),
            None => break,
        }
    }
    let _ = codex.kill();
    let _ = codex.wait();
    Err("Codex did not answer in time".into())
}
