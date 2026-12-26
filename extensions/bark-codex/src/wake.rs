//! Wakes a session of Codex: `codex queue` puts a line into it, as if its user had typed it. In an idle session
//! that starts a turn, on the account of the user. So a switch says whether bark may do that.

use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read as _, Seek as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bark_client::{ASK_SLACK, Unanswered, WAKE_PATIENCE, is_uuid, shown, tell};
use rustix::fs::OFlags;

use crate::Result;
use crate::setup::{self, NoTable};

/// The one thing in the file.
const KEY: &str = "wake";
/// How long the file may be. bark writes a few lines.
const LONGEST: u64 = 4096;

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
///
/// Without the file nobody has said anything, and bark wakes nobody. `setup --write` then turns it on.
pub struct Switch(PathBuf);

/// How it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waking {
    On,
    Off,
    /// Something is there, and bark does not know what somebody meant by it. Then it wakes nobody. With the
    /// reason, for after the path.
    Odd(String),
}

/// What became of the file when bark went out of Codex. The texts are for its user.
pub enum Removed {
    /// There was none.
    Nothing,
    /// It is deleted, or it is somebody's and stays.
    Said(String),
    /// Somebody has said no, and that stays.
    No(String),
}

impl Switch {
    /// Of the Codex that is kept there.
    pub fn at(place: Option<&str>) -> Result<Self> {
        Ok(Self(setup::folder(place)?.join("bark.toml")))
    }

    /// What the file holds, if it is there. Only one that bark may replace: it must not wake with a file that it
    /// cannot turn off. `Err` with the reason for any other, which is somebody's.
    fn holds(&self) -> std::result::Result<Option<toml::Table>, NoTable> {
        if self.0.is_symlink() {
            return Err("is a link".into());
        }
        let all = setup::table(&self.0, LONGEST)?;
        match all.iter().all(is_barks) {
            true => Ok(all),
            false => Err("holds more than bark writes".into()),
        }
    }

    /// Whether nobody has said yes or no.
    pub fn is_unsaid(&self) -> bool {
        matches!(self.holds(), Ok(None))
    }

    pub fn stands(&self) -> Waking {
        let says = match self.holds() {
            Ok(None) => Some(false),
            Ok(Some(all)) => all.get(KEY).and_then(toml::Value::as_bool),
            Err(no) => return Waking::Odd(no.why),
        };
        match says {
            Some(true) => Waking::On,
            Some(false) => Waking::Off,
            None => Waking::Odd("does not say whether it may".into()),
        }
    }

    /// Why the file is left alone, if it must be, for after its path.
    pub fn stays(&self) -> Option<String> {
        self.holds().err().map(|no| no.why)
    }

    /// Why the file is left alone by somebody who wants waking off, if it must be. `Err` when bark cannot read it:
    /// it may say yes, and then bark wakes as soon as somebody can.
    fn stays_for_good(&self) -> Result<Option<String>> {
        match self.holds() {
            Ok(_) => Ok(None),
            Err(no) if no.is_unread => Err(format!(
                "{} {}, so it stays, and bark cannot tell whether it turns waking on",
                self.shown(),
                no.why
            )
            .into()),
            Err(no) => Ok(Some(no.why)),
        }
    }

    /// Turns it off, whatever else is wrong with Codex or with bark, and so that it stays off. `false` when the
    /// file is somebody's: it stays, and wakes nobody either.
    pub fn turn_off(&self) -> Result<bool> {
        if self.stays_for_good()?.is_some() {
            return Ok(false);
        }
        let Err(error) = self.turn(false) else {
            return Ok(true);
        };
        // On a full disk nothing can be written, but a file can be emptied, or at last deleted.
        if !self.stays_off() {
            let _ = self.overwrite();
        }
        if !self.stays_off() {
            let _ = self.delete();
        }
        match self.holds() {
            Err(_) => Ok(false),
            // Without a folder of Codex, for one: bark makes none.
            Ok(None) => Err(format!(
                "waking is off, but bark could not keep that: {error}. A later `bark setup codex --write` \
                turns it on"
            )
            .into()),
            Ok(Some(_)) if self.stays_off() => Ok(true),
            Ok(Some(_)) => Err(self.and_is_on(error)),
        }
    }

    /// Whether it is off, and `setup --write` leaves it so.
    fn stays_off(&self) -> bool {
        !self.is_unsaid() && self.stands() != Waking::On
    }

    /// Turns it off in the file that is there, or in a new one. When that cannot be written to its end, less than a
    /// yes is in it. Only for where no other file can take its place: a session may find it half written.
    ///
    /// Somebody may put another file there after it was looked at, and no test shows that. So it opens the file
    /// first, without following a link, and then looks at what it has open. Do not look at the path instead, and do
    /// not let `open` empty the file.
    fn overwrite(&self) -> io::Result<()> {
        let mut options = OpenOptions::new();
        // Neither what a link leads to, nor waiting for whoever has the other end of a pipe.
        let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
        options
            .read(true)
            .write(true)
            .custom_flags(flags.bits() as i32);
        let mut file = match options.open(&self.0) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                options.create_new(true).open(&self.0)
            }
            opened => opened,
        }?;
        // It may be somebody's since it was looked at. So this looks at what it has open, not at what has the name.
        if !file.metadata()?.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut text = String::new();
        (&mut file).take(LONGEST + 1).read_to_string(&mut text)?;
        let is_long = text.len() as u64 > LONGEST;
        if is_long || !text.parse().is_ok_and(|all| is_barks(&all)) {
            return Err(ErrorKind::InvalidData.into());
        }
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(says(false).as_bytes())
    }

    /// Another file takes its place, so that a session that asks meanwhile finds one or the other. Not the place
    /// of one that is somebody's by now: Codex may have run since it was looked at.
    pub fn turn(&self, on: bool) -> Result<()> {
        self.put(on, |new| match self.stays() {
            Some(why) => Err(format!("{} {why}, so it stays", self.shown())),
            None => fs::rename(new, &self.0).map_err(|error| self.failed("write", &error)),
        })
    }

    /// Turns it on only where there is no file: whoever wrote one meanwhile has said something, and that stays.
    ///
    /// By a hard link, because that fails where the name is taken. A rename would replace a no that was written
    /// since anybody looked, and no test shows that. For the same reason a name that is taken is no fault here.
    pub fn turn_on_if_unsaid(&self) -> Result<()> {
        self.put(true, |new| match fs::hard_link(new, &self.0) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => {
                // Some file systems have no hard links.
                let why = self.failed("write", &error);
                Err(format!(
                    "{why}. `bark-codex setup --write --wake` does it in another way"
                ))
            }
            _ => Ok(()),
        })
    }

    /// Writes a new file next to it, which then gets its name.
    fn put(
        &self,
        on: bool,
        name: impl FnOnce(&Path) -> std::result::Result<(), String>,
    ) -> Result<()> {
        // Two that run at the same time do not write into one file.
        let new = self
            .0
            .with_extension(format!("toml.new.{}", std::process::id()));
        let put = fs::write(&new, says(on))
            .map_err(|error| self.failed("write", &error))
            .and_then(|()| name(&new));
        // It is gone already where it took the place of the other.
        let _ = fs::remove_file(&new);
        Ok(put?)
    }

    /// For when bark goes out of Codex: turns it off and leaves no file. But a no stays: whoever puts bark back has
    /// not said yes by that.
    pub fn remove(&self) -> Result<Removed> {
        let file = self.shown();
        if let Some(why) = self.stays_for_good()? {
            return Ok(Removed::Said(format!(
                "{file} {why}, so it stays. bark wakes nobody with it.\n"
            )));
        }
        if self.is_no() {
            return Ok(Removed::No(format!(
                "Your no to waking stays in {file}, for when bark comes back. Delete the file to forget it.\n"
            )));
        }
        match self.delete() {
            Ok(true) => Ok(Removed::Said(format!(
                "Waking is off: {file} is deleted.\n"
            ))),
            Ok(false) => Ok(Removed::Nothing),
            Err(error) => Err(self.and_is_on(self.failed("delete", &error).into())),
        }
    }

    /// Whether somebody has turned it off. On a full disk that leaves an empty file.
    fn is_no(&self) -> bool {
        let Ok(Some(all)) = self.holds() else {
            return false;
        };
        all.get(KEY)
            .is_none_or(|says| says.as_bool() == Some(false))
    }

    /// Whether there was one.
    fn delete(&self) -> io::Result<bool> {
        match fs::remove_file(&self.0) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Why it could not be turned off, and what that means.
    fn and_is_on(&self, error: Box<dyn std::error::Error>) -> Box<dyn std::error::Error> {
        match self.stands() {
            Waking::On => format!("{error}. Waking is still on").into(),
            _ => error,
        }
    }

    /// Its path, for a sentence.
    pub fn shown(&self) -> String {
        shown::path(&self.0)
    }

    fn failed(&self, what: &str, error: &io::Error) -> String {
        format!("cannot {what} {}: {error}", self.shown())
    }
}

/// What bark writes into the file.
fn says(on: bool) -> String {
    format!(
        "# Whether bark starts a turn in an idle session of Codex when mail comes for it.\n\
        # `bark-codex setup --write` writes this. With `--no-wake` it turns it off, with `--wake` on again.\n{KEY} = {on}\n"
    )
}

/// Whether nothing else is in it.
fn is_barks(all: &toml::Table) -> bool {
    all.keys().all(|key| key == KEY)
}

/// What came of it, when nothing was wrong.
pub enum Woke {
    /// The session was woken or, with `ask`, would be.
    Yes,
    /// Its user has turned that off.
    Off,
    /// Not now, and perhaps later. With the reason.
    NotYet(&'static str),
}

pub fn wake(thread: Option<&str>, ask: bool) -> Result<Woke> {
    // Codex takes another text for the name of a session, and one with a `-` for an option.
    let thread = thread.filter(|thread| is_uuid(thread));
    let thread = thread.ok_or("`wake` needs the conversation, as a UUID: `--thread UUID`")?;
    if Switch::at(setup::place()?.as_deref())?.stands() != Waking::On {
        return Ok(Woke::Off);
    }
    let codex = setup::program().ok_or(setup::ABSENT)?;
    match ask {
        true => Ok(Woke::Yes),
        false => queue(&codex, thread),
    }
}

/// Codex 0.180.0 ends with 0 when it keeps the line. That is all it says: a session that no window has open gets
/// the line when somebody opens it again. It was seen to refuse one for
/// a subagent, which has a conversation of its own.
fn queue(codex: &Path, thread: &str) -> Result<Woke> {
    let mut codex = setup::started(codex);
    codex.args(["queue", "--thread", thread, "--message", LINE]);
    // With `tell` it ends when bark ends this program: it must not put a line into a session that has ended
    // meanwhile.
    match tell(&mut codex, PATIENCE) {
        Ok(ended) if ended.success() => Ok(Woke::Yes),
        // Not what Codex wrote about it: that may have anything in it.
        Ok(_) => Ok(Woke::NotYet("Codex did not take the line for the session")),
        // On a busy computer it may only have been slow, and it may have kept the line or not.
        Err(Unanswered::Silent) => Ok(Woke::NotYet("Codex did not answer in time")),
        Err(Unanswered::Missing | Unanswered::Unstarted) => Err("`codex` does not start".into()),
    }
}
