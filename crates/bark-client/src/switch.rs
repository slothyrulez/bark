//! Whether bark may wake a session of an agent program: a turn that nobody asked for is on the account of its user, so
//! its user can turn it off. The switch is a file of bark's own next to the settings of the agent program.

use std::error::Error;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Read as _, Seek as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rustix::fs::OFlags;

use crate::{NoTable, WAKE_OFF, shown, table};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Its name.
const FILE: &str = "bark.toml";
/// The one thing in the file.
const KEY: &str = "wake";
/// How long the file may be. bark writes a few lines.
const LONGEST: u64 = 4096;

/// The agent program that a switch is for, as its sentences name it.
#[derive(Debug, Clone, Copy)]
pub struct Agent {
    /// What people call it.
    pub name: &'static str,
    /// bark's word for it. Its extension is `bark-<word>`.
    pub word: &'static str,
    /// What bark wakes there.
    pub session: &'static str,
    /// Whether bark says before a prompt there what waits.
    pub hears_at_prompts: bool,
}

/// Whether bark may wake a session, in a file of its own next to the settings of the agent program. Not among bark's:
/// an agent program may hand on only a few variables to bark's server, so that would look for them in another place
/// than `setup` wherever a variable names it.
///
/// Without the file nobody has said anything, and bark wakes nobody. `setup --write` then turns it on.
pub struct Switch {
    file: PathBuf,
    agent: Agent,
}

/// How it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waking {
    On,
    Off,
    /// Something is there, and bark does not know what somebody meant by it. Then it wakes nobody. With the
    /// reason, for after the path.
    Odd(String),
}

impl Waking {
    /// For a report, which holds nothing of the file.
    pub fn word(&self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Odd(_) => "not understood",
        }
    }
}

/// What became of the file when bark went out of the agent program. The texts are for its user.
pub enum Removed {
    /// There was none.
    Nothing,
    /// It is deleted, or it is somebody's and stays.
    Said(String),
    /// Somebody has said no, and that stays.
    No(String),
}

impl Switch {
    /// Of the agent program that keeps its settings in this folder.
    pub fn of(agent: Agent, folder: &Path) -> Self {
        let file = folder.join(FILE);
        Self { file, agent }
    }

    /// What the file holds, if it is there. Only one that bark may replace: it must not wake with a file that it
    /// cannot turn off. `Err` with the reason for any other, which is somebody's.
    fn holds(&self) -> std::result::Result<Option<toml::Table>, NoTable> {
        if self.file.is_symlink() {
            return Err("is a link".into());
        }
        let all = table(&self.file, LONGEST, self.agent.name)?;
        match all.iter().all(is_barks) {
            true => Ok(all),
            false => Err("holds more than bark writes".into()),
        }
    }

    /// Whether nobody has said yes or no.
    pub fn is_unsaid(&self) -> bool {
        matches!(self.holds(), Ok(None))
    }

    /// How `bark-<agent> wake` ends where something else wakes the session, and `how` says what. bark asks only to hear whether
    /// waking is turned off.
    pub fn wakes_elsewhere(&self, how: &str) -> Result<ExitCode> {
        match self.stands() {
            Waking::On => Err(how.into()),
            _ => Ok(WAKE_OFF.into()),
        }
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

    /// What it means that it stands so, and how to change that.
    pub fn means(&self, stands: &Waking) -> String {
        let Agent {
            word,
            session,
            hears_at_prompts,
            ..
        } = self.agent;
        let file = self.shown();
        let hears = match hears_at_prompts {
            true => "hears of its mail at your next prompt",
            false => "sees its mail when it calls `inbox`",
        };
        match stands {
            Waking::On => format!(
                "bark wakes an idle {session} when mail comes for it. Each time is a turn on your account. \
                `bark-{word} setup --write --no-wake` turns that off, in {file}.\n"
            ),
            Waking::Off => format!(
                "bark does not wake a {session}: it {hears}. `bark-{word} setup \
                --write --wake` turns that on, in {file}.\n"
            ),
            Waking::Odd(why) => format!("bark does not wake a {session}: {file} {why}.\n"),
        }
    }

    /// What a yes to the plan costs, and how to have it off. Where the agent program has no folder yet there is no
    /// place for a no.
    pub fn will_wake(&self) -> String {
        let Agent {
            name,
            word,
            session,
            ..
        } = self.agent;
        let when = match self.file.parent().is_some_and(Path::is_dir) {
            true => "now or later".into(),
            false => format!("once bark is in {name}"),
        };
        format!(
            "bark will then wake an idle {session} when mail comes for it. Each time is a turn on your account. \
            `bark-{word} setup --write --no-wake` turns that off, {when}, in {}.\n",
            self.shown()
        )
    }

    /// What a yes to the plan means for waking. A no from before stays.
    pub fn after_a_yes(&self) -> String {
        match self.stays_off() {
            true => self.means(&self.stands()),
            false => self.will_wake(),
        }
    }

    /// Turns it off, whatever else is wrong with the agent program or with bark, and says how it stands then.
    pub fn turn_off(&self) -> Result<String> {
        let is_ours = self.is_turned_off()?;
        let means = self.means(&self.stands());
        Ok(match is_ours {
            true => means,
            false => format!("{means}That file stays as it is.\n"),
        })
    }

    /// So that it stays off. `false` when the file is somebody's: it stays, and wakes nobody either.
    fn is_turned_off(&self) -> Result<bool> {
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
            // Without the folder, for one: bark makes none.
            Ok(None) => Err(format!(
                "waking is off, but bark could not keep that: {error}. A later `bark setup {} --write` \
                turns it on",
                self.agent.word
            )
            .into()),
            Ok(Some(_)) if self.stays_off() => Ok(true),
            Ok(Some(_)) => Err(self.and_is_on(error)),
        }
    }

    /// Whether it is off, and `setup --write` leaves it so.
    pub fn stays_off(&self) -> bool {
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
        let mut file = match options.open(&self.file) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                options.create_new(true).open(&self.file)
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
        file.write_all(self.says(false).as_bytes())
    }

    /// Another file takes its place, so that a session that asks meanwhile finds one or the other. Not the place
    /// of one that is somebody's by now: the agent program may have run since it was looked at.
    pub fn turn(&self, on: bool) -> Result<()> {
        self.put(on, |new| match self.stays() {
            Some(why) => Err(format!("{} {why}, so it stays", self.shown())),
            None => fs::rename(new, &self.file).map_err(|error| self.failed("write", &error)),
        })
    }

    /// Turns it on only where there is no file: whoever wrote one meanwhile has said something, and that stays.
    ///
    /// By a hard link, because that fails where the name is taken. A rename would replace a no that was written
    /// since anybody looked, and no test shows that. For the same reason a name that is taken is no fault here.
    pub fn turn_on_if_unsaid(&self) -> Result<()> {
        self.put(true, |new| match fs::hard_link(new, &self.file) {
            Err(error) if error.kind() != ErrorKind::AlreadyExists => {
                // Some file systems have no hard links.
                let why = self.failed("write", &error);
                Err(format!(
                    "{why}. `bark-{} setup --write --wake` does it in another way",
                    self.agent.word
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
            .file
            .with_extension(format!("toml.new.{}", std::process::id()));
        let put = fs::write(&new, self.says(on))
            .map_err(|error| self.failed("write", &error))
            .and_then(|()| name(&new));
        // It is gone already where it took the place of the other.
        let _ = fs::remove_file(&new);
        Ok(put?)
    }

    /// For when bark goes out of the agent program: turns it off and leaves no file. But a no stays: whoever puts bark back has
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
        match fs::remove_file(&self.file) {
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
        shown::path(&self.file)
    }

    fn failed(&self, what: &str, error: &io::Error) -> String {
        format!("cannot {what} {}: {error}", self.shown())
    }

    /// What bark writes into the file.
    fn says(&self, on: bool) -> String {
        let Agent { name, word, .. } = self.agent;
        format!(
            "# Whether bark starts a turn in an idle session of {name} when mail comes for it.\n\
            # `bark-{word} setup --write` writes this. With `--no-wake` it turns it off, with `--wake` on again.\n\
            {KEY} = {on}\n"
        )
    }
}

/// Whether nothing else is in it.
fn is_barks(all: &toml::Table) -> bool {
    all.keys().all(|key| key == KEY)
}
