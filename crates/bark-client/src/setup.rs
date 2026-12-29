//! What the setups of extensions have in common, and what they say of bark in `state`.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{Access, access};
use tokio::time::timeout;

use crate::own::{Lies, Texts, not_written};
use crate::switch::{Removed, Switch};
use crate::{Client, Folders, Load, NotRead, Reply, Request, read_file, same_program, shown};

/// What an error ends with when it came before the first change.
pub const NOTHING: &str = ", so nothing changed";
pub const AGAIN: &str = ", and then run this again";
/// The longest file of an agent program that a setup reads: far more than anybody keeps there.
pub const LONGEST: u64 = 64 * 1024 * 1024;

/// What a setup is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Show,
    /// And turn waking on, whatever was said before.
    Write {
        wake: bool,
    },
    Remove,
}

impl Change {
    /// By the options with these names. Nobody gives both of the first two.
    pub fn of(write: bool, remove: bool, wake: bool) -> Self {
        match (write, remove) {
            (true, _) => Self::Write { wake },
            (_, true) => Self::Remove,
            _ => Self::Show,
        }
    }
}

/// Whether a program with this path is bark, wherever it is.
pub fn is_bark(path: impl AsRef<Path>) -> bool {
    path.as_ref().file_name().is_some_and(|name| name == "bark")
}

/// The folder that a variable of the environment names. A path that is not full would mean another one from each folder.
pub fn full(name: &str, path: impl Into<PathBuf>) -> Result<PathBuf, String> {
    let path = path.into();
    match path.is_absolute() {
        true => Ok(path),
        false => Err(format!("{name} is not a full path{NOTHING}")),
    }
}

/// What is the matter with a file of an agent program.
pub struct Unread {
    pub why: String,
    /// Then nobody looked at what is in it.
    pub too_long: bool,
}

impl From<String> for Unread {
    fn from(why: String) -> Self {
        let too_long = false;
        Self { why, too_long }
    }
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

/// The text of a file of the agent program with this name, if it is at most so long, or `None` where there is no file.
pub fn read(file: &Path, most: u64, agent: &str) -> Result<Option<Vec<u8>>, Unread> {
    let named = shown::path(file);
    read_file(file, most).map_err(|error| match error {
        NotRead::TooLong => Unread {
            why: format!("{named} is too long for a file of {agent}"),
            too_long: true,
        },
        NotRead::NotAFile => format!("{named} is not a file").into(),
        // Of a file that is not there it says so in another way. So this is a link.
        NotRead::Failed(error) if error.kind() == io::ErrorKind::NotFound => {
            format!("{named} is a link to nothing").into()
        }
        NotRead::Failed(error) => format!("{named} cannot be read: {error}").into(),
    })
}

/// What an entry does that starts another bark, and what it did, once it is gone.
pub(crate) const OTHER_BARK: (&str, &str) = ("starts another bark", "started another bark");

/// The same of an entry that starts the bark with this path, if that is not this one.
pub fn other_bark(path: &str, bark: &str) -> Option<(&'static str, &'static str)> {
    if path == bark {
        None
    } else if Path::new(path).is_absolute() {
        Some(OTHER_BARK)
    } else {
        Some((
            "starts a bark without a full path",
            "started a bark without a full path",
        ))
    }
}

/// Something that stops a change, and that somebody has to see to.
pub struct Blocker {
    pub what: String,
    /// What somebody does about it.
    pub then: String,
}

impl Blocker {
    /// For `--remove`, which takes out only what is bark's.
    pub fn stays(&self) -> String {
        // It is a path or starts with `the`, and only the second one is a word of a sentence.
        let what = match self.what.strip_prefix("the ") {
            Some(rest) => format!("The {rest}"),
            None => self.what.clone(),
        };
        format!("{what} and stays: take it out by hand if it shall go.\n")
    }

    pub fn refusal(&self) -> String {
        format!("{}{NOTHING}: {}", self.what, self.then)
    }
}

/// What becomes of bark while `--remove` takes it out. Each part goes on its own: nothing is worse half done.
pub struct Removal {
    /// What of bark is out.
    pub out: Vec<&'static str>,
    /// What is not or may not be, and why.
    pub left: Vec<String>,
    /// What is to say when all went well.
    pub said: String,
    /// What is to say of a no to waking, only where there is something else to say.
    pub no: String,
    /// Something is or may be another way now, also when nothing is out.
    pub has_changed: bool,
}

impl Removal {
    /// The switch goes first: nobody shall have to mend something else before bark stops waking.
    pub fn of(switch: &Switch) -> Self {
        let mut its = Self {
            out: Vec::new(),
            left: Vec::new(),
            said: String::new(),
            no: String::new(),
            has_changed: false,
        };
        match switch.remove() {
            Ok(Removed::Nothing) => {}
            Ok(Removed::Said(text)) => {
                its.said = text;
                its.has_changed = true;
            }
            Ok(Removed::No(text)) => its.no = text,
            Err(error) => its.left.push(error.to_string()),
        }
        its
    }

    /// Takes a file of bark's own out, and says whether it did. What somebody else has there stays.
    pub fn take(&mut self, texts: &Texts, file: &Path) -> bool {
        let is_link = match texts.lies(file) {
            Err(why) => {
                self.cannot_tell(&why);
                return false;
            }
            Ok(Lies::Nothing) => return false,
            Ok(Lies::Foreign) => {
                self.said += &not_written(file).stays();
                return false;
            }
            Ok(Lies::Own { is_link, .. }) => is_link,
        };
        // The link, where it is one, and not what it leads to.
        if let Err(error) = fs::remove_file(file) {
            let file = shown::path(file);
            self.left.push(format!("cannot take out {file}: {error}"));
            return false;
        }
        if is_link {
            self.was_link(file);
        }
        true
    }

    /// Of a file in the place of one of bark's.
    pub fn cannot_tell(&mut self, why: &Unread) {
        let why = format!("{why}, so bark cannot tell whether it is bark's");
        self.left.push(why);
    }

    pub fn was_link(&mut self, file: &Path) {
        self.said += &format!(
            "{} was a link. The file that it led to is still there.\n",
            shown::path(file)
        );
    }

    /// The error, if something is left.
    pub fn failed(&self) -> Option<String> {
        if self.left.is_empty() {
            return None;
        }
        let out = match self.out.as_slice() {
            [] if self.has_changed => String::new(),
            [] => ". Nothing changed".into(),
            out => format!(". {}", out.join(". ")),
        };
        let said = match self.said.trim_end() {
            "" => String::new(),
            said => format!(". {}", said.replace('\n', " ")),
        };
        Some(format!("{}{out}{said}", self.left.join(". ")))
    }
}

/// The bark that somebody named. An agent program starts it from the folder of the session, so only a full path finds it.
pub fn checked(bark: &Path) -> Result<String, String> {
    let odd = |why: &str| format!("`--bark` {why}{NOTHING}: {}", shown::path(bark));
    if !bark.is_absolute() {
        return Err(odd("is not a full path"));
    }
    let Ok(found) = fs::metadata(bark) else {
        return Err(odd("is not there"));
    };
    if !found.is_file() {
        return Err(odd("is not a file"));
    }
    if !is_bark(bark) {
        // It would not know its own file again.
        return Err(odd("does not have the name `bark`"));
    }
    if !runs(bark) {
        return Err(odd("cannot be run"));
    }
    let bark = bark.to_str().ok_or_else(|| odd("is not UTF-8"))?;
    Ok(bark.into())
}

/// The bark that lies next to this program, where the installer puts both.
pub fn beside() -> Result<String, String> {
    let own = std::env::current_exe()
        .map_err(|error| format!("this program does not find itself: {error}{NOTHING}"))?;
    let mut bark = own.with_file_name("bark");
    if !runs(&bark) {
        // On a Mac, a program that was started through a link is named by the link.
        bark = own
            .canonicalize()
            .map_or(bark, |real| real.with_file_name("bark"));
    }
    if !runs(&bark) {
        return Err(format!(
            "there is no bark next to this program: {}. Name yours with `--bark`",
            shown::path(&bark)
        ));
    }
    let bark = bark.into_os_string().into_string();
    bark.map_err(|_| format!("the path of bark is not UTF-8{NOTHING}"))
}

/// The bark to work with.
pub fn named_or_beside(bark: Option<&Path>) -> Result<String, String> {
    bark.map_or_else(beside, checked)
}

/// The bark that asks for `state`, or the one next to this program. Whether it is a program at its place is not for a report
/// to judge. What is said of it is only from here: `bark report` has these sentences from every extension.
pub struct Asks(Option<String>);

impl Asks {
    pub fn of(bark: Option<&Path>) -> Self {
        Self(match bark {
            Some(bark) => bark.to_str().map(str::to_owned),
            None => beside().ok(),
        })
    }

    /// Of something that starts the bark with this path. A setup goes by the text of a path. But a report says how things are,
    /// and a link to this bark starts it.
    pub fn starts(&self, named: &str) -> &'static str {
        match self.0.as_deref() {
            Some(asks) if named == asks => "starts this bark",
            Some(asks) if same_program(named, asks) => "starts this bark, by another path",
            _ => "starts another bark than this one",
        }
    }

    /// How a file of bark's stands. `passed` is for the end, where the agent program may pass over the file.
    pub fn stands(&self, lies: Result<Lies, Unread>, passed: &str) -> String {
        match lies {
            Err(_) => "cannot be read".into(),
            Ok(Lies::Nothing) => format!("missing{passed}"),
            Ok(Lies::Foreign) => "another file has the name".into(),
            Ok(Lies::Own { its, .. }) => {
                let stands = its.bark.map_or("is there", |bark| self.starts(&bark));
                let older = if its.is_now {
                    ""
                } else {
                    ", with an older text"
                };
                format!("{stands}{older}{passed}")
            }
        }
    }
}

/// How long the node may take to say what waits.
const ASKS: Duration = Duration::from_secs(2);

/// The mailboxes of this agent program in which mail waits, and whose session named no conversation. With an extension each session
/// names one, and none of them gets such a mailbox: so nobody sees that mail. None if no node runs or it does not say.
#[tokio::main(flavor = "current_thread")]
pub async fn shared_with_mail(agent: &str) -> Vec<String> {
    let asks = async {
        let folders = Folders::locate(|name| std::env::var_os(name)).ok()?;
        let mut client = Client::connect(&folders).await.ok()?;
        match client.ask(&Request::Status).await.ok()? {
            Reply::Status(status) => Some(status.mailboxes),
            _ => None,
        }
    };
    let all = timeout(ASKS, asks).await.ok().flatten();
    let is_shared = |its: &Load| {
        let is_its = its.agent.as_ref().is_some_and(|its| its.as_str() == agent);
        is_its && its.conversation.is_none() && its.waiting > 0
    };
    let all = all.into_iter().flatten().map(|(load, _)| load);
    all.filter(is_shared)
        .map(|its| its.name.to_string())
        .collect()
}

/// Whether this is a file that this user can run.
fn runs(program: &Path) -> bool {
    program.is_file() && access(program, Access::EXEC_OK).is_ok()
}

/// A key of an entry of bark's, as it may be said. Somebody else wrote it, so only a plain word is repeated.
pub fn key(key: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !key.is_empty() && key.len() <= 40 && key.chars().all(plain) {
        format!("`{key}`")
    } else {
        "a key that is no plain word".into()
    }
}

/// Such keys in a sentence, if there are any. No more than somebody reads.
pub fn keys(said: &[String]) -> Option<String> {
    let (named, rest) = said.split_at(said.len().min(5));
    let rest = match rest.len() {
        0 => String::new(),
        rest => format!(" and {rest} more"),
    };
    (!named.is_empty()).then(|| format!("{}{rest}", named.join(", ")))
}

/// Whether this user can put a file into the folder of this one: it is written under another name first, beside the
/// old one. Where there is no folder yet, the question is about the one that it is made in. A link to nothing is
/// there: no folder can be made in its place.
pub fn can_write_beside(file: &Path) -> Result<(), Blocker> {
    let mut folders = file.ancestors().skip(1);
    let Some(folder) = folders.find(|folder| folder.exists() || folder.is_symlink()) else {
        return Ok(());
    };
    let named = shown::path(folder);
    let (what, first) = if !folder.exists() {
        (
            format!("the folder {named} is a link to nothing"),
            "make the folder that it leads to, or take the link away",
        )
    } else if !folder.is_dir() {
        (format!("{named} is not a folder"), "take it away")
    } else if access(folder, Access::WRITE_OK | Access::EXEC_OK).is_err() {
        (
            format!("cannot write into the folder {named}"),
            "give yourself the right to write there",
        )
    } else {
        return Ok(());
    };
    let then = format!("{first}{AGAIN}");
    Err(Blocker { what, then })
}

/// Whether this user can put something else into this file, which is written under another name first.
pub fn can_write(file: &Path) -> Result<(), Blocker> {
    match access(file, Access::WRITE_OK) {
        Ok(()) => Ok(()),
        Err(_) => Err(Blocker {
            what: format!("cannot write {}", shown::path(file)),
            then: format!("give yourself the right to write it{AGAIN}"),
        }),
    }
}

/// So often in all it begins with a file that others write at the same time.
const TRIES: u32 = 3;

/// Changes a file that others write too, such as the settings of an agent program, and loses nothing of theirs. `make` gets
/// what the file holds, or `None` where there is none, and gives the new text with whatever its caller wants back, or `None`
/// if nothing is to change. The new text is on the disk before the last look at the file, and only its name is missing then.
/// Who has saved something until that look finds it there: `make` is asked again, with that, and what it gave before is
/// dropped. The file keeps its mode, and a new one gets `0o600`. In the place of a link there would be a plain file then, so the
/// caller has to give the file that it leads to.
pub fn change<T>(
    file: &Path,
    most: u64,
    mut make: impl FnMut(Option<&[u8]>) -> Result<Option<(String, T)>, String>,
) -> Result<Option<T>, String> {
    let named = shown::path(file);
    for _ in 0..TRIES {
        let had = read_file(file, most).map_err(|error| {
            let why = match error {
                NotRead::TooLong => "is too long".into(),
                NotRead::NotAFile => "is not a file".into(),
                NotRead::Failed(error) => format!("cannot be read: {error}"),
            };
            format!("{named} {why}")
        })?;
        let mode = fs::metadata(file).map_or(0o600, |it| it.permissions().mode() & 0o777);
        let Some((text, made)) = make(had.as_deref())? else {
            return Ok(None);
        };
        let is_same = || read_file(file, most).is_ok_and(|now| now == had);
        if put_while(file, &text, mode, is_same)? {
            return Ok(Some(made));
        }
    }
    Err(format!("somebody keeps changing {named}"))
}

/// Puts the file there whole or not at all: an agent program may load it at any time. So all of it is written under
/// another name first, which only this run has, and which no agent program takes for one of its files. It runs what is in
/// it, so with `0o600` for `mode` nobody else may write it, whatever was allowed before.
pub fn put(file: &Path, text: &str, mode: u32) -> Result<(), String> {
    put_while(file, text, mode, || true).map(drop)
}

/// The same, but `false` and nothing changed if it `may` not any more when only the name is missing.
fn put_while(
    file: &Path,
    text: &str,
    mode: u32,
    may: impl FnOnce() -> bool,
) -> Result<bool, String> {
    let new = filled(&new_name(file), text.as_bytes(), mode)?;
    let put = match may() {
        true => fs::rename(&new, file)
            .map(|()| true)
            .map_err(|error| cannot(file, &error)),
        false => Ok(false),
    };
    if put != Ok(true) {
        let _ = fs::remove_file(&new);
    }
    put
}

/// Whether `put` and `change` can write this file, by trying. It leaves nothing but a folder that was missing.
pub fn can_put(file: &Path) -> Result<(), String> {
    tries(&new_name(file))
}

/// The file from before bark, beside the one that bark changes. All of it is on the disk before the change, under a name
/// that only this run has, and it goes again when nothing comes of the change. Of two setups at once only the one that
/// changed the file gives its copy the name, so the other one takes none away.
pub struct Before {
    copy: PathBuf,
    new: Option<PathBuf>,
}

impl Before {
    /// `was` is what `file` held. The copy gets its mode.
    pub fn of(copy: PathBuf, file: &Path, was: &[u8]) -> Result<Self, String> {
        let mode = fs::metadata(file).map_err(|error| cannot(&copy, &error))?;
        let new = filled(&copy, was, mode.permissions().mode() & 0o777)?;
        let new = Some(new);
        Ok(Self { copy, new })
    }

    /// Whether it can be written, by trying.
    pub fn can_be(copy: &Path) -> Result<(), String> {
        tries(copy)
    }

    /// The change is done. The copy gets its name now, but never in the place of a file that has it by then: that one is
    /// older.
    pub fn stays(mut self) {
        let Some(new) = self.new.take() else {
            return;
        };
        // A second name for the same file never goes over anything. Some file systems have none, and a link to nothing may
        // be in the way.
        if fs::hard_link(&new, &self.copy).is_ok() || self.copy.exists() {
            let _ = fs::remove_file(new);
        } else {
            // If that fails too, all of it still lies there, under a name that begins with the right one.
            let _ = fs::rename(new, &self.copy);
        }
    }
}

impl Drop for Before {
    fn drop(&mut self) {
        if let Some(new) = &self.new {
            let _ = fs::remove_file(new);
        }
    }
}

fn cannot(path: &Path, error: &io::Error) -> String {
    format!("cannot write {}: {error}", shown::path(path))
}

fn new_name(file: &Path) -> PathBuf {
    let mut new = file.as_os_str().to_owned();
    new.push(".bark-new");
    new.into()
}

fn tries(name: &Path) -> Result<(), String> {
    let (new, _) = fresh(name)?;
    let _ = fs::remove_file(new);
    Ok(())
}

/// How many names `fresh` tries for one file.
const NAMES: usize = 8;

/// A new file, for this user alone, under a name that only this run has: this one, a dot and the number of this process.
/// Never a file that is there already. So nothing is written through a link that somebody put there, and two that run at
/// once do not write each other's files.
///
/// A run that was ended while it wrote leaves its file, and a later one may have the same number: in a container it is
/// always the same small one. So where the name is taken, the next one is tried, with a number after it.
fn fresh(name: &Path) -> Result<(PathBuf, File), String> {
    if let Some(folder) = name.parent() {
        fs::create_dir_all(folder).map_err(|error| cannot(folder, &error))?;
    }
    let mut again = 0;
    loop {
        let mut own = name.as_os_str().to_owned();
        own.push(format!(".{}", std::process::id()));
        if again > 0 {
            own.push(format!(".{again}"));
        }
        let new = PathBuf::from(own);
        let mut options = File::options();
        match options.write(true).create_new(true).mode(0o600).open(&new) {
            Ok(made) => return Ok((new, made)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && again + 1 < NAMES => {
                again += 1;
            }
            Err(error) => return Err(cannot(&new, &error)),
        }
    }
}

/// Such a file with all of this in it, on the disk. It gets its mode only then: one that is left in part stays this user's
/// alone. One that cannot be filled is taken away.
fn filled(name: &Path, text: &[u8], mode: u32) -> Result<PathBuf, String> {
    let (new, mut made) = fresh(name)?;
    let written = made
        .write_all(text)
        .and_then(|()| made.set_permissions(fs::Permissions::from_mode(mode)))
        .and_then(|()| made.sync_all());
    match written {
        Ok(()) => Ok(new),
        Err(error) => {
            let _ = fs::remove_file(&new);
            Err(cannot(&new, &error))
        }
    }
}
