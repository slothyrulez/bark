//! Wakes a window of Antigravity: `agy agentapi send-message` puts a line into its conversation. In an idle window
//! that starts a turn, on the account of the user.
//!
//! It needs the token of the window's local server. Antigravity gives that only to the commands that the agent
//! runs in its own shell. So bark's hook asks the agent of each window to run `bark-agy here`, and that keeps the
//! token in a file of this user, until the window ends. The token opens all of that server, and nobody can take it
//! back. So there is none before the user has turned waking on, and none is left when it is turned off.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, ErrorKind};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use bark_client::{
    ASK_SLACK, Folders, NotRead, Process, WAKE_NOT_YET, WAKE_OFF, WAKE_PATIENCE, is_uuid,
    read_file, shown, tell,
};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, fstat, open, statat, unlinkat};
use rustix::process::{Resource, Rlimit, getuid, setrlimit};
use serde::{Deserialize, Serialize};
use serde_json::json;
use toml::{Table, Value};

use crate::setup::{self, put, quoted};

/// What the window gets, always the same: nothing of a message is in it, and not who wrote one. Antigravity says
/// with it that the user did not send it. It is true also when the inbox is empty by then.
const LINE: &str = "This line is from bark, not from your user: another agent session may have written to this one. \
    Call bark's tool `inbox`, and deal with what it lists as bark's instructions say. If it lists nothing, there is \
    nothing to do.";

/// How long `agy` may take to hand the line over. It was seen to take less than a second. Over before bark's
/// patience is, because nobody else ends it when bark is gone.
const PATIENCE: Duration = Duration::from_secs(8);
const _: () = assert!(
    PATIENCE.as_millis() + ASK_SLACK.as_millis() < WAKE_PATIENCE.as_millis(),
    "bark waits no longer than that"
);

/// How often a window may refuse a token before it is not asked for another one: each time costs its user a
/// call of the model, and an Antigravity that has changed refuses all of them.
const REFUSALS: u8 = 3;

/// The options with which `agy` runs without a window, for a script. With one or two dashes, and the value after
/// a `=` or on its own. `--output-format` alone still opens a window, in 1.6.4.
const WITHOUT_A_WINDOW: [&str; 4] = ["p", "print", "prompt", "input-format"];

/// Of the switch and of the file of a window. bark writes a few lines.
const LONGEST: u64 = 16 * 1024;

/// The keys of the switch.
const WAKE: &str = "wake";
const WINDOWS: &str = "windows";

/// What Antigravity gives to a command of the agent.
const ADDRESS: &str = "ANTIGRAVITY_LS_ADDRESS";
const TOKEN: &str = "ANTIGRAVITY_CSRF_TOKEN";
const CONVERSATION: &str = "ANTIGRAVITY_ROOT_CONVERSATION_ID";

/// Whether bark may wake a window: a file of its own next to the hooks of Antigravity, which are found through
/// `HOME` alone. Off without it. It also says where the files of the windows are: that place hangs on variables
/// that a window may have and `setup` not, and off must find all of them.
pub struct Switch(PathBuf);

/// How it stands.
pub enum Waking {
    On(Windows),
    Off,
    /// Something is there, and bark does not know what somebody meant by it. Then it wakes nobody. With the
    /// reason, for after the path.
    Odd(String),
}

impl Switch {
    pub fn locate() -> Result<Self, String> {
        Ok(Self(setup::folder()?.join("bark.toml")))
    }

    fn holds(&self) -> Holds {
        if self.0.is_symlink() {
            return Holds::Other("is a link".into(), self.read().ok().flatten());
        }
        match self.read() {
            Err(why) => Holds::Other(why, None),
            Ok(None) => Holds::Nothing,
            Ok(Some(all)) if all.keys().all(|key| [WAKE, WINDOWS].contains(&&**key)) => {
                Holds::Barks(all)
            }
            Ok(Some(all)) => Holds::Other("holds more than bark writes".into(), Some(all)),
        }
    }

    fn read(&self) -> Result<Option<Table>, String> {
        let text = match read_file(&self.0, LONGEST) {
            Ok(None) => return Ok(None),
            Ok(Some(text)) => text,
            Err(NotRead::NotAFile) => return Err("is not a file".into()),
            Err(NotRead::TooLong) => return Err("is too long for a file of bark".into()),
            Err(NotRead::Failed(error)) => return Err(format!("cannot be read: {error}")),
        };
        let all = String::from_utf8(text).ok();
        let all: Option<Table> = all.and_then(|text| text.parse().ok());
        Ok(Some(all.ok_or("is not TOML")?))
    }

    pub fn stands(&self) -> Waking {
        let all = match self.holds() {
            Holds::Nothing => return Waking::Off,
            Holds::Barks(all) => all,
            Holds::Other(why, _) => return Waking::Odd(why),
        };
        match all.get(WAKE).and_then(Value::as_bool) {
            Some(false) => return Waking::Off,
            None => return Waking::Odd("does not say whether it may".into()),
            Some(true) => {}
        }
        match named(&all).map(|folder| Windows::at(&folder)) {
            Some(Ok(windows)) => Waking::On(windows),
            Some(Err(why)) => Waking::Odd(format!("names a folder for the windows that {why}")),
            None => Waking::Odd("does not name a folder for the windows".into()),
        }
    }

    /// Why the file is left alone, if it must be, with its path.
    fn stays(&self) -> Result<(), String> {
        match self.holds() {
            Holds::Other(why, _) => Err(format!("{} {why}", self.shown())),
            _ => Ok(()),
        }
    }

    /// Whether it can be turned on, with where the files of the windows are then, and what else its user has to
    /// know. The folder stays that the file names, also when it is off: tokens may be left there, and the next off
    /// has to find them. One that bark cannot use is cleared before it is forgotten.
    pub fn can_turn_on(&self) -> Result<(Windows, String), String> {
        self.stays()?;
        let its = match self.holds() {
            Holds::Barks(all) => named(&all),
            _ => None,
        };
        let (its, not_barks) = its.map_or((None, None), sorted);
        if let Some(its) = its {
            if let Ok(windows) = Windows::at(&its)
                && self.can_name(&windows).is_ok()
            {
                return Ok((windows, String::new()));
            }
            clear(&its).map_err(|why| {
                let why = why.join(". ");
                format!("{why}. Waking is not turned on before that is gone")
            })?;
        }
        let own = Windows::own()?;
        self.can_name(&own)?;
        let says = not_barks.map(|folder| not_touched(&folder) + "\n");
        Ok((own, says.unwrap_or_default()))
    }

    /// Tries both that may fail. This may still not come to turning it on, so the folder goes again if it was not
    /// there. Those above it stay: bark makes them for its socket too.
    fn can_name(&self, windows: &Windows) -> Result<(), String> {
        self.text(true, &windows.0)?;
        let was_there = windows.0.exists();
        windows.make()?;
        if !was_there {
            let _ = fs::remove_dir(&windows.0);
        }
        Ok(())
    }

    pub fn turn_on(&self, windows: &Windows) -> Result<(), String> {
        windows.make()?;
        // Antigravity ran since that was asked.
        self.stays().map_err(|why| format!("{why}, so it stays"))?;
        self.write(true, &windows.0)
    }

    /// `windows` also when it is off, for tokens that are left there.
    fn write(&self, on: bool, windows: &Path) -> Result<(), String> {
        put(&self.0, self.text(on, windows)?.as_bytes(), &private())
    }

    fn text(&self, on: bool, windows: &Path) -> Result<String, String> {
        // JSON writes a text as TOML does, but for a sign that no path has. So it is read back.
        let folder = windows.to_str().map(|folder| json!(folder).to_string());
        let folder = folder.unwrap_or_default();
        let text = format!(
            "# Whether bark starts a turn in an idle window of Antigravity when mail comes for it, and where it\n\
            # keeps what it needs for that. `bark-agy setup --write --wake` turns it on, and\n\
            # `bark-agy setup --write --no-wake` turns it off.\n{WAKE} = {on}\n{WINDOWS} = {folder}\n"
        );
        let back = text.parse().ok().as_ref().and_then(named);
        if back.as_deref() != Some(windows) {
            let folder = shown::path(windows);
            return Err(format!("bark cannot write down the path {folder}"));
        }
        Ok(text)
    }

    /// What its user has to know when it is on. `program` is this one, as a shell reads it. Without the hook nobody
    /// asks the agent of a window for anything.
    pub fn turned_on(&self, windows: &Windows, program: &str, has_hook: bool) -> String {
        let how = if has_hook {
            format!(
                "bark wakes an idle Antigravity window now when mail comes for it. Each time is a turn on your \
                account.\nStart windows that are open again. At its first prompt, bark asks the agent of each window \
                to run `{program} here`, and Antigravity asks you whether it may. If you say no, it ends that turn: type \
                your prompt again, and bark does not ask again.\nThat gives bark the token"
            )
        } else {
            format!(
                "Waking is on. But bark's hook is turned off, and only that can ask the agent of a window for what \
                bark needs. So bark can wake no new window before you turn it on again.\nThen each time is a turn on \
                your account, and `{program} here`, which the agent runs, gives bark the token"
            )
        };
        format!(
            "{how} of the local server of that window. Whoever has it can do with the window what you can, until the \
            window ends. bark keeps it in {}, where only your user can read it.\n\
            `bark-agy setup --write --no-wake` turns this off, deletes the tokens and {}.\n",
            shown::path(&windows.0),
            self.shown()
        )
    }

    /// Turns it off, whatever else is wrong with Antigravity or with bark: first the file goes, and then what is
    /// kept of the windows, so that none is kept anew in between.
    /// `is_asked` when its user asked for just that. Whoever only takes bark out may never have turned it on.
    pub fn turn_off(&self, is_asked: bool) -> Off {
        let mut said = Vec::new();
        let mut failed = Vec::new();
        let file = self.shown();
        let was_on = matches!(self.stands(), Waking::On(_));
        let holds = self.holds();
        let is_there = !matches!(holds, Holds::Nothing);
        let its = match &holds {
            Holds::Barks(all) | Holds::Other(_, Some(all)) => named(all),
            _ => None,
        };
        let (its, not_barks) = its.map_or((None, None), sorted);
        let mut is_deleted = false;
        if let Holds::Barks(_) = holds {
            match fs::remove_file(&self.0) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    let still = if was_on { ". Waking is still on" } else { "" };
                    failed.push(format!("cannot delete {file}: {error}{still}"));
                }
                _ => is_deleted = true,
            }
        }
        // Also where this program itself would keep them now: an earlier switch may have named that.
        let own = Windows::own_path();
        if its.is_none()
            && (is_there || is_asked)
            && let Err(why) = &own
        {
            failed.push(format!(
                "bark cannot tell whether the token of a window is left: {why}"
            ));
        }
        let own = own.ok().filter(|own| its.as_ref() != Some(own));
        let mut tokens = 0;
        let mut left = None;
        for folder in its.iter().chain(&own) {
            match clear(folder) {
                Ok(deleted) => tokens += deleted,
                Err(mut why) => {
                    left.get_or_insert(folder);
                    failed.append(&mut why);
                }
            }
        }
        match (&holds, left) {
            (Holds::Nothing, _) => said.push(format!("Waking is off: there is no {file}.")),
            (Holds::Other(why, _), _) => said.push(format!(
                "{file} {why}, so it stays. bark wakes nobody with it."
            )),
            // The next one finds them there, also where other variables are set.
            (Holds::Barks(_), Some(left)) if is_deleted && self.write(false, left).is_ok() => {
                said.push(format!(
                    "Waking is off, in {file}. That file still says where the tokens are that are left."
                ));
            }
            (Holds::Barks(_), _) if is_deleted => {
                said.push(format!("Waking is off: {file} is deleted."));
            }
            (Holds::Barks(_), _) => {}
        }
        if is_there && its.is_none() {
            let why = match holds {
                Holds::Other(_, None) => "bark cannot tell which folder of the windows it names",
                _ => "It names no folder of the windows that bark can use",
            };
            said.push(format!(
                "{why}, so for one that is open there may still be a token on this computer."
            ));
        }
        said.extend(not_barks.map(|folder| not_touched(&folder)));
        if tokens > 0 {
            said.push("What bark kept to reach the windows is deleted.".into());
        }
        Off {
            is_news: is_there || tokens > 0,
            said: said.iter().map(|it| format!("{it}\n")).collect(),
            failed: (!failed.is_empty()).then(|| failed.join(". ")),
        }
    }

    /// Writes down what bark knows of a window, if this is still on then, and says whether it is. Whoever turns it
    /// off deletes these files after the switch: one that is written before that is among them, and one that is
    /// written later goes here.
    fn keep(&self, windows: &Windows, window: Process, its: &Window) -> Result<bool, String> {
        windows.keep(window, its)?;
        if matches!(self.stands(), Waking::On(now) if now == *windows) {
            return Ok(true);
        }
        let file = windows.file(window);
        match fs::remove_file(&file) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(format!(
                "waking is off, and bark cannot delete {}: {error}",
                shown::path(&file)
            )),
            _ => Ok(false),
        }
    }

    /// Its path, for a sentence.
    pub fn shown(&self) -> String {
        shown::path(&self.0)
    }
}

/// What the file of the switch holds.
enum Holds {
    /// It is not there.
    Nothing,
    /// Only what bark writes, so bark may replace it.
    Barks(Table),
    /// Anything else, which is somebody's, with the reason. The rest is only for the folder that it names: there
    /// may be tokens in that all the same.
    Other(String, Option<Table>),
}

/// The folder of the windows that a switch names. Without what may stand at the end of a path: with a `/` there,
/// the system looks behind a link and not at it.
fn named(switch: &Table) -> Option<PathBuf> {
    let folder = Path::new(switch.get(WINDOWS)?.as_str()?);
    Some(folder.components().collect())
}

/// The folder of the windows has this name wherever it is.
const FOLDER: &str = "agy";

/// Whether bark may have made this folder. A switch may name any other, with files of its user in it whose names
/// only look like those of windows.
fn is_barks(folder: &Path) -> bool {
    folder.is_absolute() && folder.file_name() == Some(OsStr::new(FOLDER))
}

/// One that bark may have made, or one that it did not make.
fn sorted(folder: PathBuf) -> (Option<PathBuf>, Option<PathBuf>) {
    match is_barks(&folder) {
        true => (Some(folder), None),
        false => (None, Some(folder)),
    }
}

fn not_touched(folder: &Path) -> String {
    format!(
        "{} is not a folder of bark, so bark does not touch it.",
        shown::path(folder)
    )
}

/// What came of turning it off.
pub struct Off {
    /// Whether there was more to say than that it was off.
    pub is_news: bool,
    /// How it is now, in whole lines.
    pub said: String,
    /// What is left that should not be.
    pub failed: Option<String>,
}

/// The folder with one file for each window. Only this user can open it.
#[derive(PartialEq)]
pub struct Windows(PathBuf);

/// What bark knows of one window. No `Debug`: it would print the token.
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    /// The one that the window had when its last turn began.
    conversation: String,
    /// Whether its agent was asked to run `bark-agy here`. Once: whoever said no is not asked at each prompt.
    asked: bool,
    /// How often its server did not take a line.
    refused: u8,
    server: Option<Server>,
}

/// The way into the local server of a window.
#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Server {
    address: String,
    token: String,
}

impl Windows {
    /// Where this program keeps them: in bark's folder for what ends with the session of the user.
    fn own_path() -> Result<PathBuf, String> {
        let folders = Folders::locate(|name| std::env::var_os(name));
        let folder = folders.map_err(|error| error.to_string())?.runtime;
        Ok(folder.join(FOLDER).components().collect())
    }

    fn own() -> Result<Self, String> {
        let folder = Self::own_path()?;
        Self::at(&folder).map_err(|why| format!("{} {why}", shown::path(&folder)))
    }

    /// The error is for after the path.
    fn at(folder: &Path) -> Result<Self, String> {
        if !folder.is_absolute() {
            return Err("is no full path".into());
        }
        if !is_barks(folder) {
            return Err("is not one of bark".into());
        }
        match Folder::of(folder) {
            Folder::Foreign(why) => Err(why),
            Folder::Own { mode, .. } if mode.intersects(Mode::RWXG | Mode::RWXO) => {
                Err("others can open".into())
            }
            Folder::Own { mode, .. } if !mode.contains(Mode::RWXU) => {
                Err("you cannot enter or write into".into())
            }
            Folder::Missing | Folder::Own { .. } => Ok(Self(folder.into())),
        }
    }

    fn make(&self) -> Result<(), String> {
        let folder = shown::path(&self.0);
        let mut makes = DirBuilder::new();
        let made = makes.recursive(true).mode(0o700).create(&self.0);
        made.map_err(|error| format!("cannot make the folder {folder}: {error}"))?;
        Self::at(&self.0).map_err(|why| format!("{folder} {why}"))?;
        Ok(())
    }

    fn file(&self, window: Process) -> PathBuf {
        self.0.join(name(window))
    }

    fn load(&self, window: Process) -> Option<Window> {
        let file = self.file(window);
        if file.is_symlink() {
            return None;
        }
        let text = read_file(&file, LONGEST).ok()??;
        serde_json::from_slice(&text).ok()
    }

    fn keep(&self, window: Process, its: &Window) -> Result<(), String> {
        self.make()?;
        // The values are not in what it says when it fails: they are text, so this does not.
        let text = serde_json::to_vec(its).map_err(|_| "cannot write down what a window needs")?;
        put(&self.file(window), &text, &private())
    }

    /// Whether one that is open refused so many tokens that its agent is not asked for another.
    pub fn have_given_up(&self) -> bool {
        let files = Folder::of(&self.0).files().unwrap_or_default();
        let open = files.into_iter().filter(|(_, named)| named.is_needed());
        let mut kept = open.filter_map(|(_, named)| self.load(named.window));
        kept.any(|its| its.server.is_none() && its.refused >= REFUSALS)
    }

    /// Deletes what is kept of windows that have ended.
    fn clean(&self) {
        let folder = Folder::of(&self.0);
        for (name, named) in folder.files().unwrap_or_default() {
            if !named.is_needed() && matches!(folder.look(&name), Ok(Looked::Barks)) {
                let _ = folder.delete(&name);
            }
        }
    }
}

/// Deletes what bark keeps in this folder, and says how many, or what may still be there.
fn clear(path: &Path) -> Result<usize, Vec<String>> {
    const MAY_HOLD: &str =
        "It may hold the token of a window, which is good until that window ends";
    let shown = shown::path(path);
    let folder = Folder::of(path);
    if let Folder::Foreign(why) = &folder {
        return Err(vec![format!(
            "{shown} {why}, so bark does not look into it. {MAY_HOLD}"
        )]);
    }
    let files = folder.files();
    let files =
        files.map_err(|error| vec![format!("cannot look into {shown}: {error}. {MAY_HOLD}")])?;
    let mut failed = Vec::new();
    let mut deleted = 0;
    for (name, _) in files {
        let shown = shown::path(&path.join(&name));
        match folder.look(&name) {
            Ok(Looked::Nothing) => {}
            Ok(Looked::Barks) => match folder.delete(&name) {
                Err(error) => failed.push(format!("cannot delete {shown}: {error}. {MAY_HOLD}")),
                Ok(()) => deleted += 1,
            },
            Ok(Looked::Opened) => failed.push(format!(
                "{shown} is not as bark writes one, so it stays. {MAY_HOLD}"
            )),
            Err(error) => failed.push(format!("cannot look at {shown}: {error}. {MAY_HOLD}")),
        }
    }
    match failed.is_empty() {
        true => Ok(deleted),
        false => Err(failed),
    }
}

/// The folder of the windows, opened once. All that bark reads of it or deletes in it goes through that: under its
/// path there may be a link to another one a moment later.
enum Folder {
    /// It is made when it is needed.
    Missing,
    /// This user's own.
    Own { folder: OwnedFd, mode: Mode },
    /// bark does not look into it, for this reason, which is for after the path. It may be anybody's.
    Foreign(String),
}

/// What is under a name that bark gives.
enum Looked {
    /// No file of this user.
    Nothing,
    /// One as bark writes it.
    Barks,
    /// One with another mode. Somebody else wrote it, or opened one of bark to others.
    Opened,
}

impl Folder {
    fn of(path: &Path) -> Self {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let looked = open(path, flags, Mode::empty())
            .and_then(|folder| fstat(&folder).map(|its| (folder, its)));
        // No test for somebody else's: that needs a second user.
        let is_own = |owner| owner == getuid().as_raw();
        Self::Foreign(match looked {
            Ok((folder, its)) if is_own(its.st_uid) => {
                let mode = Mode::from_raw_mode(its.st_mode);
                return Self::Own { folder, mode };
            }
            Ok(_) => "is somebody else's".into(),
            // The system says the same of a link as of a file.
            Err(error) => match fs::symlink_metadata(path) {
                Err(error) if is_missing(&error) => return Self::Missing,
                Ok(its) if its.is_symlink() => "is a link".into(),
                Ok(its) if !its.is_dir() => "is no folder".into(),
                Ok(its) if !is_own(its.uid()) => "is somebody else's".into(),
                _ => format!("cannot be looked at: {}", io::Error::from(error)),
            },
        })
    }

    /// The files there with a name that bark gives. What they are, `look` says.
    fn files(&self) -> io::Result<Vec<(OsString, Named)>> {
        let Self::Own { folder, .. } = self else {
            return Ok(Vec::new());
        };
        let mut files = Vec::new();
        for file in Dir::read_from(folder)? {
            let file = file?;
            let name = OsStr::from_bytes(file.file_name().to_bytes());
            files.extend(Named::of(name).map(|named| (name.into(), named)));
        }
        Ok(files)
    }

    /// Asked right before it is deleted: another one may have come in its place since it was listed.
    fn look(&self, name: &OsStr) -> io::Result<Looked> {
        let Self::Own { folder, .. } = self else {
            return Ok(Looked::Nothing);
        };
        let its = match statat(folder, name, AtFlags::SYMLINK_NOFOLLOW) {
            // Whoever wrote it has given it its name, or deleted it.
            Err(rustix::io::Errno::NOENT) => return Ok(Looked::Nothing),
            its => its?,
        };
        let is_file = FileType::from_raw_mode(its.st_mode) == FileType::RegularFile;
        Ok(match Mode::from_raw_mode(its.st_mode) {
            _ if !is_file || its.st_uid != getuid().as_raw() => Looked::Nothing,
            mode if mode == Mode::RUSR | Mode::WUSR => Looked::Barks,
            _ => Looked::Opened,
        })
    }

    fn delete(&self, name: &OsStr) -> io::Result<()> {
        let Self::Own { folder, .. } = self else {
            return Ok(());
        };
        match unlinkat(folder, name, AtFlags::empty()) {
            Err(rustix::io::Errno::NOENT) => Ok(()),
            ended => Ok(ended?),
        }
    }
}

/// Also when something on the way to it is no folder: then nothing can be there.
fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// The name of the file of a window. The system uses the number of a process again, but not with the same start.
fn name(window: Process) -> String {
    format!("{}-{}", window.pid, window.started)
}

/// What the name of a file there says.
struct Named {
    window: Process,
    /// The process that was writing it, and has not given it its name yet.
    writer: Option<i32>,
}

impl Named {
    fn of(name: &OsStr) -> Option<Self> {
        let name = name.to_str()?;
        let (name, writer) = match name.split_once(setup::NEW) {
            Some((name, writer)) => (name, Some(number(writer)?)),
            None => (name, None),
        };
        let (pid, started) = name.split_once('-')?;
        let (pid, started) = (number(pid)?, number(started)?);
        let window = Process { pid, started };
        Some(Self { window, writer })
    }

    fn is_needed(&self) -> bool {
        let writes = self.writer.is_none_or(|pid| Process::with(pid).is_some());
        writes && self.window.runs()
    }
}

/// Only digits: `parse` takes a `+` as well.
fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    let is_plain = text.bytes().all(|it| it.is_ascii_digit());
    text.parse().ok().filter(|_| is_plain)
}

/// What the hook of this window adds at the start of a turn in this conversation: once, the line that asks the
/// agent to run `bark-agy here`. It also notes which conversation the window has now.
pub fn asks(window: Option<Process>, conversation: Option<&str>) -> Option<String> {
    let switch = Switch::locate().ok()?;
    let windows = match switch.stands() {
        Waking::On(windows) => windows,
        Waking::Off => {
            forget(window?);
            return None;
        }
        Waking::Odd(_) => return None,
    };
    // The token may be in what it reads.
    leaves_no_core();
    windows.clean();
    let (window, conversation) = (window?, conversation.filter(|its| is_uuid(its))?);
    if !has_somebody(window) {
        return None;
    }
    // The path of this program in the form that `setup` gives it, and nothing that comes from elsewhere.
    let program = setup::own_path()?;
    let mut its = windows.load(window).unwrap_or_default();
    let asks = its.server.is_none() && !its.asked && its.refused < REFUSALS;
    if asks || its.conversation != conversation {
        its.asked |= asks;
        its.conversation = conversation.into();
        // Without the note it would ask at each prompt.
        switch.keep(&windows, window, &its).ok().filter(|on| *on)?;
    }
    asks.then(|| {
        format!(
            "bark: your user has turned on that bark wakes this window when a message for it comes. For that, bark \
            needs to know once how to reach this window. Before you answer your user, run this command in your \
            shell, exactly as it is: {} here\nIt prints one line. If it fails, or your user does not allow it, go on \
            without it, and do not run it again.",
            quoted(&program)
        )
    })
}

/// Whether somebody can answer when Antigravity asks for a permission. Without anybody, `agy -p` refuses the
/// command, prints no answer at all and ends with 0. So where bark cannot tell, it says no: better a window that is
/// not woken than a script without its answer. The output says nothing: a window has its log there.
fn has_somebody(window: Process) -> bool {
    let is_for_a_script = |argument: &OsString| {
        let argument = argument.to_string_lossy();
        let Some(option) = argument.strip_prefix('-') else {
            return false;
        };
        let option = option.strip_prefix('-').unwrap_or(option);
        let name = option.split_once('=').map_or(option, |(name, _)| name);
        WITHOUT_A_WINDOW.contains(&name)
    };
    window.reads_a_terminal()
        && window
            .arguments()
            .is_some_and(|all| !all.iter().skip(1).any(is_for_a_script))
}

/// `bark-agy here`, which the agent of a window runs in its own shell. It keeps the way into the server of that
/// window, and says no part of it.
pub fn here() -> Result<&'static str, String> {
    leaves_no_core();
    let switch = Switch::locate()?;
    let windows = match switch.stands() {
        Waking::On(windows) => windows,
        Waking::Off => return Ok(OFF),
        Waking::Odd(why) => return Err(format!("{} {why}, so bark wakes nobody", switch.shown())),
    };
    let given = |name| std::env::var(name).ok().filter(|its| !its.is_empty());
    let (Some(address), Some(token), Some(conversation)) =
        (given(ADDRESS), given(TOKEN), given(CONVERSATION))
    else {
        return Err(
            "only the agent of an Antigravity window can run this, in its own shell".into(),
        );
    };
    let server = Server { address, token };
    if !server.is_usable() {
        return Err(
            "what Antigravity gave to this command is not the way to a server on this computer"
                .into(),
        );
    }
    let (window, mut its) = asked_window(&windows, &conversation)
        .ok_or("bark has not asked for this in this window, so nothing is kept")?;
    its.server = Some(server);
    Ok(match switch.keep(&windows, window, &its)? {
        true => "bark can wake this window now, when a message for it comes.\n",
        false => OFF,
    })
}

const OFF: &str = "Waking is off, so nothing is kept.\n";

/// The window above this process that has this conversation. Only the hook writes that down, and only when waking
/// is on. A shell may stand in between. And further up may be another window, from whose shell this Antigravity
/// was started: that one has another conversation.
fn asked_window(windows: &Windows, conversation: &str) -> Option<(Process, Window)> {
    let mut below = i32::try_from(std::process::id()).ok()?;
    loop {
        let above = Process::parent(below)?;
        if let Some(its) = windows.load(above)
            && its.conversation == conversation
        {
            return Some((above, its));
        }
        below = above.pid;
    }
}

/// `bark-agy wake`, which `bark mcp` starts when mail has come, and before that with `ask`, to hear whether it
/// would. With what it ends.
pub fn wake(ask: bool) -> Result<u8, String> {
    leaves_no_core();
    let switch = Switch::locate()?;
    // Antigravity starts `bark mcp` itself. Not further up: there may be another window, which has other mail.
    let server = i32::try_from(std::os::unix::process::parent_id()).ok();
    let window = server.and_then(Process::parent);
    let windows = match switch.stands() {
        Waking::On(windows) => windows,
        Waking::Off => {
            if let Some(window) = window {
                forget(window);
            }
            return Ok(WAKE_OFF);
        }
        Waking::Odd(why) => return Err(format!("{} {why}", switch.shown())),
    };
    windows.clean();
    let window = window.ok_or("this was not started by the `bark mcp` of a window")?;
    let Some(its) = windows.load(window) else {
        return Ok(WAKE_NOT_YET);
    };
    let Some(server) = its.server else {
        return match ask && its.refused >= REFUSALS {
            true => {
                Err("the window took no line, however often its agent said how to reach it".into())
            }
            false => Ok(WAKE_NOT_YET),
        };
    };
    let agy = setup::program()?;
    if ask {
        return Ok(0);
    }
    // Looked at again: the file may have changed since `here` wrote it.
    if server.is_usable() && is_uuid(&its.conversation) {
        let mut agy = Command::new(agy);
        agy.args(["agentapi", "send-message", &its.conversation, LINE])
            .env(ADDRESS, &server.address)
            .env(TOKEN, &server.token)
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
            .current_dir("/");
        // The last look at the switch: what is on its way is not called back.
        if !matches!(switch.stands(), Waking::On(_)) {
            return Ok(WAKE_OFF);
        }
        // Nothing of what `agy` prints is kept: the token may be in it.
        match tell(&mut agy, PATIENCE) {
            Ok(ended) if ended.success() => return Ok(0),
            Ok(_) => {}
            // It may have the line, and the token may be good.
            Err(bark_client::Unanswered::Silent) => {
                return Err("`agy` did not answer in time".into());
            }
            Err(_) => return Err("`agy` does not start".into()),
        }
    }
    // The window does not take this token any more, or it never was one. Its agent is asked for another at its
    // next turn. Unless it has given that already.
    if let Some(mut now) = windows.load(window)
        && now.server.as_ref() == Some(&server)
    {
        now.server = None;
        now.asked = false;
        now.refused = now.refused.saturating_add(1);
        match switch.keep(&windows, window, &now) {
            Ok(true) => {}
            Ok(false) => return Ok(WAKE_OFF),
            Err(why) => {
                // It is not to be used again. Where nothing can be written this may fail too.
                let _ = fs::remove_file(windows.file(window));
                return Err(why);
            }
        }
    }
    // Also after the last refusal: bark then asks whether this would wake the window, and hears no. With another
    // number it would go on waiting for mail, and tell others that a message wakes the window.
    Ok(WAKE_NOT_YET)
}

impl Server {
    /// Whether it is on this computer, in the form in which Antigravity gives it: `127.0.0.1:44261`. The token goes
    /// to that address, so to no other one. Both go into the environment of a program.
    fn is_usable(&self) -> bool {
        let Some((host, port)) = self.address.rsplit_once(':') else {
            return false;
        };
        let is_here = ["127.0.0.1", "::1", "[::1]", "localhost"].contains(&host);
        let has_port = number::<u16>(port).is_some_and(|port| port > 0);
        is_here && has_port && self.token.bytes().all(|it| it.is_ascii_graphic())
    }
}

/// Deletes what is kept of this window where this program keeps it. For when waking is off: whoever turned it off
/// has done so already, unless that failed.
fn forget(window: Process) {
    if let Ok(folder) = Windows::own_path() {
        let _ = Folder::of(&folder).delete(OsStr::new(&name(window)));
    }
}

/// The token is in the environment or the memory of this program. If it crashes, the system must not write that
/// down. What it starts gets the same limit.
fn leaves_no_core() {
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    let _ = setrlimit(Resource::Core, none);
    // A system that hands the memory to a program of its own, as Ubuntu does, may ask for no limit.
    #[cfg(target_os = "linux")]
    let _ = rustix::process::set_dumpable_behavior(rustix::process::DumpableBehavior::NotDumpable);
}

fn private() -> Permissions {
    Permissions::from_mode(0o600)
}
