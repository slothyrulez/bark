//! What the setups of extensions share that put files of bark's own into the folder of an agent program, which loads
//! them by itself. bark knows such a file by its whole text. Whatever else lies there is somebody's, and stays.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rustix::fs::{Access, access};
use tokio::time::timeout;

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

/// What stands in a text for the path of bark.
const PATH: &str = "\"/the/path/of/bark\"";

/// Longer than any file of bark's own with any path is: then it is not bark's.
const LONGEST_OWN: u64 = 256 * 1024;

/// A file that a bark wrote.
pub struct Script {
    /// The bark that it starts, if it is one that starts a bark.
    pub bark: Option<String>,
    /// It has the text of now.
    pub is_now: bool,
}

impl Script {
    /// By the text of the path. One that starts none is right for every bark.
    pub fn starts_another(&self, bark: &str) -> bool {
        self.bark.as_deref().is_some_and(|its| its != bark)
    }
}

/// Each text that a bark has written into one file, the one of now first. When it changes, the old one goes to the end
/// of the list: a bark that did not know it any more would leave its own file behind, and take it for somebody else's. One
/// that went out with a release stays there word for word, so take it from the tag, not from the branch that you began on.
pub struct Texts(pub &'static [&'static str]);

impl Texts {
    /// The file for this bark. The path is in it as JSON, which JavaScript reads as the same text, and Python too once
    /// it has put the halves of a character together: no path can end the text and go on as code. What a terminal does
    /// not show is written out, so that a plan shows what is written.
    pub fn render(&self, bark: &str) -> String {
        rendered(self.0[0], bark)
    }

    /// `None` for whatever no bark has written, also if only a sign of it is another one.
    pub fn parse(&self, file: &[u8]) -> Option<Script> {
        let file = std::str::from_utf8(file).ok()?;
        self.0.iter().enumerate().find_map(|(number, text)| {
            let is_now = number == 0;
            let Some((before, after)) = text.split_once(PATH) else {
                let bark = None;
                return (*text == file).then_some(Script { bark, is_now });
            };
            let path = file.strip_prefix(before)?.strip_suffix(after)?;
            let bark: String = serde_json::from_str(path).ok()?;
            let is_barks = Path::new(&bark).is_absolute() && is_bark(&bark);
            (is_barks && rendered(text, &bark) == file).then_some(Script {
                bark: Some(bark),
                is_now,
            })
        })
    }

    /// What lies in the place of this file.
    pub fn lies(&self, file: &Path) -> Result<Lies, Unread> {
        let is_link = file.is_symlink();
        let text = match read_file(file, LONGEST_OWN) {
            Ok(None) => return Ok(Lies::Nothing),
            Ok(Some(text)) => text,
            Err(NotRead::NotAFile | NotRead::TooLong) => return Ok(Lies::Foreign),
            // Of a file that is not there it says so in another way. So this is a link to nothing.
            Err(NotRead::Failed(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Lies::Foreign);
            }
            Err(NotRead::Failed(error)) => {
                return Err(format!("{} cannot be read: {error}", shown::path(file)).into());
            }
        };
        let its = self.parse(&text);
        Ok(its.map_or(Lies::Foreign, |its| Lies::Own { its, is_link }))
    }
}

fn rendered(text: &str, bark: &str) -> String {
    let path = serde_json::Value::from(bark).to_string();
    text.replacen(PATH, &shown::json(&path), 1)
}

/// What lies in the place of a file of bark's.
pub enum Lies {
    Nothing,
    Own {
        its: Script,
        /// It is behind a link.
        is_link: bool,
    },
    /// Not what bark writes, or no file at all.
    Foreign,
}

/// What a setup does about a file of bark's.
pub enum FileStep {
    Keep,
    Add,
    /// With what is there now, and what was there.
    Replace(&'static str, &'static str),
    Blocked(Blocker),
}

impl FileStep {
    /// `lies` is what is in its place now.
    pub fn of(file: &Path, lies: Lies, bark: &str) -> Self {
        match lies {
            Lies::Nothing => Self::Add,
            Lies::Foreign => Self::Blocked(not_written(file)),
            Lies::Own { its, .. } if its.is_now && !its.starts_another(bark) => Self::Keep,
            // What it leads to may be in a repository of its user, and a file in the place of the link would come
            // apart from it.
            Lies::Own { is_link: true, .. } => Self::Blocked(Blocker {
                what: format!("{} is a link", shown::path(file)),
                then: format!("take it away{AGAIN}"),
            }),
            Lies::Own { its, .. } if its.starts_another(bark) => {
                Self::Replace("starts another bark", "started another bark")
            }
            Lies::Own { .. } => Self::Replace("has an older text", "had an older text"),
        }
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

/// About something else in the place of a file of bark's.
pub fn not_written(file: &Path) -> Blocker {
    Blocker {
        what: format!("{} is not as bark writes it", shown::path(file)),
        // Not another name: the agent program may load it under that too.
        then: format!("move it out of that folder{AGAIN}"),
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
