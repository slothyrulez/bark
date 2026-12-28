//! Puts bark into OpenCode, and takes it out again: a plugin of two files, which are bark's alone, in the folder from which
//! OpenCode loads such. And no server `bark` in the settings: OpenCode would start that one too, once for each folder. The
//! settings are its user's, and OpenCode has no command that takes a server out. So bark cuts out that one entry, keeps
//! the file from before, and stops at whatever it cannot leave as it is.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::slice;
use std::time::Duration;

use bark_client::setup::{
    AGAIN, Blocker, Lies, NOTHING, Texts, Unread, beside, can_write_beside, change, checked,
    named_or_beside, put, shared_with_mail,
};
use bark_client::switch::{Agent, Removed, Switch, Waking};
use bark_client::{
    NOT_INSTALLED, NOTHING_TO_DO, STATE_READS, Unanswered, ask, is_version, on_path, same_program,
    shown, state_fits,
};
use rustix::fs::{Access, access};

use crate::settings::{FILES, Server, Settings, WINDOW, folder as folder_of};

/// The plugin: a file for OpenCode's service, which names the bark that it starts, and one for each window.
const SERVICE: Texts = Texts(&[include_str!("server.js")]);
const WINDOWS: Texts = Texts(&[include_str!("tui.js")]);
/// Longer than any of these with any path is: then it is not bark's.
const LONGEST_FILE: u64 = 256 * 1024;
/// Under which names `plugins` in the settings turns them off.
const ID: &str = "bark";
const WINDOW_ID: &str = "bark-window";

/// The plugin asks again whether it may wake when a turn ends.
const AFTER_ITS_TURN: &str = "A session that is open now is woken once its next turn has ended.\n";

/// How long `opencode` may take to say its version, and how much is kept of what it says. A change of this that takes
/// `state` over its time does not build.
const AGENT: Duration = Duration::from_secs(6);
const _: () = assert!(state_fits(&[AGENT]));
const MOST: usize = 16 * 1024;
/// The longest file of the settings that `setup` reads: far more than anybody keeps there.
const LONGEST: u64 = 64 * 1024 * 1024;

/// What `agent: ` says when there is no OpenCode. Then nothing more is said.
const NOT_FOUND: &str = "not found";
/// Not "is not installed": somebody may reach theirs in another way.
const NO_OPENCODE: &str = "bark finds no OpenCode: `opencode` is not on the PATH.";

/// For the switch, and what it says.
const OPENCODE: Agent = Agent {
    name: "OpenCode",
    word: "opencode",
    session: "session of OpenCode",
};

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    /// And turn waking on, whatever was said before.
    Write {
        wake: bool,
    },
    Remove,
}

/// What it says when it is done and how it ends then, or why it is not done.
pub fn setup(change: Change, bark: Option<&Path>) -> Result<(String, u8), String> {
    let files = Files::locate();
    let named = files.and_then(|files| Ok((files, bark.map(checked).transpose()?)));
    if change == Change::Remove {
        // What is taken out is known without a bark, and without the place of this program.
        return remove(&named?.0);
    }
    let has_opencode = found().is_some();
    let planned = named.and_then(|(files, named)| {
        let bark = match named {
            Some(bark) => bark,
            None => beside()?,
        };
        let plan = Plan::of(files, bark).map_err(|why| format!("{why}{NOTHING}"))?;
        Ok(match change {
            Change::Write { wake } => plan.carry_out(wake).map(|said| (said, 0)),
            // Asked to change something, it fails over this as over anything else.
            _ if !plan.is_done() && !has_opencode => Ok(not_installed()),
            _ => plan.shown(),
        })
    });
    match planned {
        // Where it cannot tell what is to do and there is no OpenCode, that is the first thing to say.
        Err(_) if change == Change::Show && !has_opencode => Ok(not_installed()),
        planned => planned?,
    }
}

/// The files of the plugin whole, as `--write` writes them for this bark.
pub fn files(bark: Option<&Path>) -> Result<(String, u8), String> {
    let files = Files::locate()?;
    let bark = named_or_beside(bark)?;
    let whole = |part| format!("{}:\n\n{}", shown::path(&files.of(part)), text(part, &bark));
    Ok((PARTS.map(whole).join("\n"), 0))
}

/// Whether bark may wake a session of the OpenCode that keeps its settings where this program finds them.
pub fn switch() -> Result<Switch, String> {
    Ok(Switch::of(OPENCODE, &folder()?))
}

/// Whether bark wakes a session, and what is missing if it would.
fn waking(switch: &Switch, is_off: bool) -> String {
    match switch.stands() {
        Waking::On if is_off => format!(
            "Waking is turned on, in {}. bark is turned off in OpenCode, so no session is woken.\n",
            switch.shown()
        ),
        stands => switch.means(&stands),
    }
}

fn not_installed() -> (String, u8) {
    (format!("{NO_OPENCODE}\n"), NOT_INSTALLED)
}

/// For a bug report: the version of OpenCode after `agent: `, then how each of bark's two files stands there, and what the
/// settings have besides them. Only sentences from here and the number of the version. It never fails, and waits for
/// nothing but the one answer of `opencode`.
pub fn state(bark: Option<&Path>) -> String {
    let agent = version().unwrap_or_else(|(why, _)| why.into());
    // Every machine gets every extension, so this is the usual case. What an OpenCode left behind says nothing.
    if agent == NOT_FOUND {
        return format!("agent: {agent}\n");
    }
    let Ok(files) = Files::locate() else {
        return format!("agent: {agent}\nSettings: not found\n");
    };
    // Whether the bark that asks is a program at its place is not for a report to judge.
    let bark = match bark {
        Some(bark) => bark.to_str().map(str::to_owned),
        None => beside().ok(),
    };
    // `setup` goes by the text of a path. But a report says how things are, and a link to this bark starts it.
    let starts = |named: &str| match bark.as_deref() {
        Some(asks) if named == asks => "starts this bark",
        Some(asks) if same_program(named, asks) => "starts this bark, by another path",
        _ => "starts another bark than this one",
    };
    let read = |names: &[&str]| -> Vec<_> {
        let read = |name: &&str| Settings::read(&files.folder.join(name), STATE_READS).transpose();
        names.iter().filter_map(read).collect()
    };
    let settings = read(&FILES);
    let passed = |settings: &[Result<Settings, Unread>], id| {
        let says = settings.iter().rev().find_map(|file| match file {
            Ok(file) => file.plugin(id).map(Some),
            Err(_) => Some(None),
        });
        match says {
            None | Some(Some(true)) => "",
            Some(Some(false)) => ", turned off in the settings",
            Some(None) => ", and the settings may turn it off",
        }
    };
    let part = |part: Part, passed: &str| match files.lies(part) {
        Err(_) => "cannot be read".into(),
        Ok(Lies::Nothing) => format!("missing{passed}"),
        Ok(Lies::Foreign) => "another file has the name".into(),
        Ok(Lies::Own { its, .. }) => {
            let stands = its.bark.as_deref().map_or("is there", starts);
            let older = if its.is_now {
                ""
            } else {
                ", with an older text"
            };
            format!("{stands}{older}{passed}")
        }
    };
    let service = part(Part::Service, passed(&settings, ID));
    let window = part(Part::Window, passed(&read(&[WINDOW]), WINDOW_ID));
    let mut servers = Vec::new();
    for file in &settings {
        match file {
            Err(why) if why.too_long => {
                servers.push("not looked at, the file is too long".to_owned());
            }
            Err(_) => servers.push("not understood".into()),
            Ok(file) => servers.extend(file.servers().map(|server| match server.entry {
                Err(_) => "another server has the name".into(),
                Ok(entry) => {
                    let off = if entry.off { ", turned off" } else { "" };
                    format!("{}{off}", starts(&entry.command))
                }
            })),
        }
    }
    // There may be more than one, and a second line for the same says more than a word about it.
    let servers = match servers.is_empty() {
        true => "Server in the settings: none\n".into(),
        false => servers
            .iter()
            .map(|stands| format!("Server in the settings: {stands}\n"))
            .collect::<String>(),
    };
    let waking = files.switch.stands().word();
    format!(
        "agent: {agent}\nFile for the service: {service}\nFile for the windows: {window}\n{servers}Waking: {waking}\n"
    )
}

/// A line that `opencode --version` prints, without the name of the program.
fn without_name(line: &str) -> &str {
    line.strip_prefix("opencode v").unwrap_or(line)
}

/// The version that `opencode --version` prints, or why there is none, and then what it printed. Only a line that is a version
/// as a whole counts, also behind the name of the program: a number somewhere in what it prints may be anything.
fn version() -> Result<String, (&'static str, String)> {
    let Some(opencode) = found() else {
        return Err((NOT_FOUND, String::new()));
    };
    let mut opencode = Command::new(opencode);
    // From a folder that is no project.
    opencode.current_dir("/").arg("--version");
    let answer = match ask(&mut opencode, AGENT, MOST) {
        Ok(answer) => answer,
        Err(Unanswered::Missing | Unanswered::Unstarted) => {
            return Err(("does not start", String::new()));
        }
        Err(Unanswered::Silent) => return Err(("does not answer", String::new())),
    };
    let version = answer
        .lines()
        .map(without_name)
        .find(|line| is_version(line));
    let version = version.map(str::to_owned);
    version.ok_or(("says nothing", answer.said))
}

/// One before 2.0 does not load such a plugin, and a server that works must not go for it. So this also stops at one of which
/// it does not know the version.
fn may_be_too_old() -> Option<Blocker> {
    let needs = "bark's plugin needs OpenCode 2.0 or newer, and";
    let too_old = |version: &str| {
        let major = version.split('.').next().and_then(|it| it.parse().ok());
        major.is_none_or(|major: u32| major < 2).then(|| Blocker {
            what: format!("{needs} this is {}", shown::said(version, false)),
            then: format!("update OpenCode{AGAIN}"),
        })
    };
    let (why, printed) = match version() {
        Ok(version) => return too_old(&version),
        Err(why) => why,
    };
    // One from before a release may have more behind the numbers than a version for a report has.
    let is_early = |line: &&str| {
        let numbers = line.split(['-', '+']).next();
        numbers.is_some_and(is_version) && !line.contains(char::is_whitespace)
    };
    let line = printed.lines().map(without_name);
    if let Some(early) = line.map(str::trim).find(is_early) {
        return too_old(early);
    }
    let why = match printed.lines().map(str::trim).find(|it| !it.is_empty()) {
        Some(line) => format!("names no version: {}", shown::said(line, false)),
        None => why.into(),
    };
    Some(Blocker {
        what: format!("{needs} `opencode --version` {why}"),
        then: format!("see to that, or update OpenCode{AGAIN}"),
    })
}

/// Takes out what is bark's, each part on its own: nothing is worse half done. The switch goes first: nobody shall have to
/// mend something else before bark stops waking. What somebody else has under one of the names stays, and is said.
fn remove(files: &Files) -> Result<(String, u8), String> {
    // What of bark is out, and what is not or may not be, and why.
    let mut out = Vec::new();
    let mut left = Vec::new();
    // What is to say when all went well.
    let mut said = String::new();
    let mut has_changed = false;

    // What is to say of a no to waking, only where there is something else to say.
    let mut no = String::new();
    match files.switch.remove() {
        Ok(Removed::Nothing) => {}
        Ok(Removed::Said(text)) => {
            said = text;
            has_changed = true;
        }
        Ok(Removed::No(text)) => no = text,
        Err(error) => left.push(error.to_string()),
    }

    let mut plugin = false;
    for part in PARTS {
        let path = files.of(part);
        let file = shown::path(&path);
        match files.lies(part) {
            Err(why) => left.push(format!("{why}, so bark cannot tell whether it is bark's")),
            Ok(Lies::Nothing) => {}
            Ok(Lies::Foreign) => said += &not_written(&path).stays(),
            // The link, where it is one, and not what it leads to.
            Ok(Lies::Own { is_link, .. }) => match fs::remove_file(&path) {
                Err(error) => left.push(format!("cannot take out {file}: {error}")),
                Ok(()) => {
                    plugin = true;
                    if is_link {
                        said += &format!(
                            "{file} was a link. The file that it led to is still there.\n"
                        );
                    }
                }
            },
        }
    }
    if plugin {
        out.push("The plugin is out");
        // bark made it. It stays where something else is in it.
        let _ = fs::remove_dir(files.plugin());
    }

    let mut server = false;
    for name in FILES {
        let path = files.folder.join(name);
        let settings = match Settings::read(&path, LONGEST) {
            Ok(None) => continue,
            Ok(Some(settings)) => settings,
            Err(why) => {
                left.push(format!(
                    "{why}, so bark cannot tell whether its server is in it"
                ));
                continue;
            }
        };
        let (own, others): (Vec<_>, Vec<_>) =
            settings.servers().partition(|server| server.entry.is_ok());
        for other in others {
            if let Err(why) = other.entry {
                said += &not_barks(&path, other.path, why).stays();
            }
        }
        if own.is_empty() {
            continue;
        }
        let gone = Cut::of(&settings, &own).map_err(|blocker| {
            let then = blocker.then.strip_suffix(AGAIN).unwrap_or(&blocker.then);
            format!("{}: {then}", blocker.what)
        });
        // The same once more, if somebody writes there meanwhile.
        let cut = |now: &Settings| {
            let own: Vec<_> = now.servers().filter(|it| it.entry.is_ok()).collect();
            match own.is_empty() {
                true => Ok(None),
                false => Cut::of(now, &own).map(Some),
            }
        };
        match gone.and_then(|_| Cut::carry_out(&path, cut)) {
            Err(why) => left.push(why),
            Ok(None) => {}
            Ok(Some(copy)) => {
                server = true;
                // Somebody set that, and it is gone with the entry. The keys, never what they hold.
                let more = own.iter().find_map(|its| its.entry.as_ref().ok()?.more());
                let had = more.map(|more| format!(" It had {more}, which bark does not write."));
                said += &format!(
                    "The server `bark` is gone from {}.{} The file from before is {copy}.\n",
                    shown::path(&path),
                    had.unwrap_or_default()
                );
            }
        }
    }
    if server {
        out.push("The server is out");
    }

    if !left.is_empty() {
        let out = match out.as_slice() {
            [] if has_changed => String::new(),
            [] => ". Nothing changed".into(),
            out => format!(". {}", out.join(". ")),
        };
        let said = match said.trim_end() {
            "" => String::new(),
            said => format!(". {}", said.replace('\n', " ")),
        };
        return Err(format!("{}{out}{said}", left.join(". ")));
    }
    if !out.is_empty() {
        let gone = "bark is no longer in OpenCode. A window that is open now is without it in a few seconds.";
        return Ok((format!("{gone}\n{said}{no}"), 0));
    }
    if found().is_some() {
        return Ok((format!("bark is not in OpenCode.\n{said}{no}"), 0));
    }
    // bark does not show what is said with a 4.
    let code = if said.is_empty() { NOT_INSTALLED } else { 0 };
    let none = format!("{NO_OPENCODE} Nothing of bark is in its settings.\n{said}");
    Ok((none, code))
}

/// One of the two files of the plugin.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Service,
    Window,
}

/// In the order in which they are written: without the second, OpenCode has the tools of bark all the same.
const PARTS: [Part; 2] = [Part::Service, Part::Window];

/// How a file of the plugin stands.
struct Its {
    /// The bark that it starts, if it is the one that starts one.
    bark: Option<String>,
    /// It has the text of now.
    is_now: bool,
}

/// What matters here of what OpenCode's folder holds.
struct Files {
    folder: PathBuf,
    /// bark's own, whether it wakes.
    switch: Switch,
}

impl Files {
    fn locate() -> Result<Self, String> {
        let folder = folder()?;
        let switch = Switch::of(OPENCODE, &folder);
        Ok(Self { folder, switch })
    }

    /// The folder of the plugin, which is bark's.
    fn plugin(&self) -> PathBuf {
        self.folder.join("plugins/bark")
    }

    fn of(&self, part: Part) -> PathBuf {
        self.plugin().join(match part {
            Part::Service => "server.js",
            Part::Window => "tui.js",
        })
    }

    /// What lies in the place of a file of the plugin.
    fn lies(&self, part: Part) -> Result<Lies<Its>, Unread> {
        Lies::at(&self.of(part), LONGEST_FILE, |text| match part {
            Part::Service => SERVICE.parse(text).map(|its| Its {
                bark: Some(its.bark),
                is_now: its.is_now,
            }),
            Part::Window => {
                let is_now = WINDOWS.is_now(text)?;
                let bark = None;
                Some(Its { bark, is_now })
            }
        })
    }
}

/// What bark writes there.
fn text(part: Part, bark: &str) -> String {
    match part {
        Part::Service => SERVICE.render(bark),
        Part::Window => WINDOWS.render(bark),
    }
}

/// Where OpenCode keeps what its user set, found as OpenCode finds it.
fn folder() -> Result<PathBuf, String> {
    let named = |name: &str| std::env::var_os(name).filter(|named| !named.is_empty());
    let full = |name: &str, path: OsString| match Path::new(&path).is_absolute() {
        true => Ok(PathBuf::from(path)),
        false => Err(format!("{name} is not a full path{NOTHING}")),
    };
    if let Some(own) = named("OPENCODE_CONFIG_DIR") {
        return full("OPENCODE_CONFIG_DIR", own);
    }
    let all = match named("XDG_CONFIG_HOME") {
        Some(all) => full("XDG_CONFIG_HOME", all)?,
        None => full("HOME", named("HOME").unwrap_or_default())?.join(".config"),
    };
    Ok(all.join("opencode"))
}

/// About a server `bark` that starts no bark.
fn not_barks(file: &Path, path: &[&str], why: &str) -> Blocker {
    Blocker {
        what: format!(
            "the server `bark` under `{}` in {} is not bark's ({why})",
            folder_of(path),
            shown::path(file)
        ),
        then: format!("give it another name there or take it out by hand{AGAIN}"),
    }
}

/// About something else in the place of a file of bark's.
fn not_written(file: &Path) -> Blocker {
    Blocker {
        what: format!("{} is not as bark writes it", shown::path(file)),
        then: format!("move it out of that folder{AGAIN}"),
    }
}

/// How one file of the settings is without the servers that are bark's.
struct Cut {
    file: PathBuf,
    was: String,
    new: String,
}

impl Cut {
    /// The error is why bark leaves that file alone.
    fn of(settings: &Settings, own: &[Server]) -> Result<Self, Blocker> {
        let file = &settings.file;
        let keeps = |why: &str| {
            let places: Vec<_> = own.iter().map(|its| folder_of(its.path)).collect();
            Blocker {
                what: format!(
                    "bark does not take its server out of {}, which {why}",
                    shown::path(file)
                ),
                then: format!(
                    "take out `bark` under `{}` there{AGAIN}",
                    places.join("` and `")
                ),
            }
        };
        // What it leads to may be in a repository of its user, and a file in the place of the link would come apart from
        // it.
        if file.is_symlink() {
            return Err(keeps("is a link"));
        }
        // The same, only that no name says so.
        if fs::metadata(file).is_ok_and(|it| it.nlink() > 1) {
            return Err(keeps("has a second name, a hard link"));
        }
        if !settings.is_plain {
            return Err(keeps("has comments, or a comma after the last value"));
        }
        let new = settings.without(own);
        let new = new.ok_or_else(|| keeps("is written in a way that bark does not change"))?;
        Ok(Self {
            file: file.clone(),
            was: settings.marked(&settings.text),
            new: settings.marked(&new),
        })
    }

    /// Where the file as it is now will lie: beside it, under the first name that nothing has.
    fn copy(&self) -> PathBuf {
        let named = |number: usize| {
            let mut name = self.file.clone().into_os_string();
            name.push(".before-bark");
            if number > 1 {
                name.push(format!(".{number}"));
            }
            PathBuf::from(name)
        };
        let is_free = |copy: &PathBuf| fs::symlink_metadata(copy).is_err();
        (1..).map(named).find(is_free).unwrap_or_else(|| named(1))
    }

    fn can_be_done(&self) -> Result<(), Blocker> {
        if access(&self.file, Access::WRITE_OK).is_err() {
            return Err(Blocker {
                what: format!("cannot write {}", shown::path(&self.file)),
                then: format!("give yourself the right to write it{AGAIN}"),
            });
        }
        can_write_beside(&self.file)
    }

    /// Keeps the file as it was. That comes first, and everything else stays as it is when it cannot be written.
    fn keep(&self) -> Result<Kept, String> {
        let copy = self.copy();
        let write = || {
            let mode = fs::metadata(&self.file)?.permissions().mode() & 0o777;
            let mut options = File::options();
            // Never one that is there by now.
            let mut kept = options
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&copy)?;
            // From here on it is bark's, and goes when anything fails.
            let copy = Kept {
                copy: copy.clone(),
                stays: false,
            };
            kept.write_all(self.was.as_bytes())?;
            kept.sync_all()?;
            Ok(copy)
        };
        write().map_err(|error: io::Error| format!("cannot write {}: {error}", shown::path(&copy)))
    }

    /// Takes what `cut` says out of the file as it is by then: OpenCode or its user may write there at the same time. The name
    /// of the copy, as it may be said. `None` when there is nothing to take out any more.
    fn carry_out(
        file: &Path,
        cut: impl Fn(&Settings) -> Result<Option<Self>, Blocker>,
    ) -> Result<Option<String>, String> {
        let kept = change(file, LONGEST, |now| {
            let Some(now) = now else {
                return Ok(None);
            };
            let settings = Settings::of(file, now.into()).map_err(|error| error.why)?;
            let Some(cut) = cut(&settings).map_err(|blocker| blocker.what)? else {
                return Ok(None);
            };
            let kept = cut.keep()?;
            Ok(Some((cut.new, kept)))
        })?;
        Ok(kept.map(Kept::stays))
    }
}

/// The copy of the file from before. It goes again unless the new file is in its place.
struct Kept {
    copy: PathBuf,
    stays: bool,
}

impl Kept {
    fn stays(mut self) -> String {
        self.stays = true;
        shown::path(&self.copy)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if !self.stays {
            let _ = fs::remove_file(&self.copy);
        }
    }
}

/// What is to do, from one look at everything. Without an option it is shown, and `--write` carries it out, so the two
/// cannot say different things.
struct Plan {
    files: Files,
    bark: String,
    plugin: Vec<(Part, FileStep)>,
    servers: ServerStep,
    /// What its user turned off there, in a sentence.
    off: Option<String>,
}

enum FileStep {
    Keep,
    Add,
    /// With what is there now, and what was there.
    Replace(&'static str, &'static str),
    Blocked(Blocker),
}

enum ServerStep {
    /// These are a bark's, and the plugin stands for all of them. There may be none. With what is to say of one that is not
    /// this bark's: what it does now, and what it did.
    Go(Vec<(Cut, Option<(&'static str, &'static str)>)>),
    Blocked(Blocker),
}

impl Plan {
    /// The error is what it could not read.
    fn of(files: Files, bark: String) -> Result<Self, Unread> {
        let mut settings = Vec::new();
        for name in FILES {
            settings.extend(Settings::read(&files.folder.join(name), LONGEST)?);
        }
        let window = Settings::read(&files.folder.join(WINDOW), LONGEST)?;
        let off = turned_off(&settings, window.as_ref());
        let servers = ServerStep::of(&settings, &bark);
        let mut plugin = Vec::new();
        for part in PARTS {
            plugin.push((part, FileStep::of(&files, part, &bark)?));
        }
        Ok(Self {
            files,
            bark,
            plugin,
            servers,
            off,
        })
    }

    /// Nothing is to do, also because its user turned it off.
    fn is_done(&self) -> bool {
        self.is_off() || (self.is_in() && !self.files.switch.is_unsaid())
    }

    /// Its user turned bark off in OpenCode. Then nothing is woken either, and they may want nothing of bark now.
    fn is_off(&self) -> bool {
        self.off.is_some()
    }

    fn has_plugin(&self) -> bool {
        let mut steps = self.plugin.iter();
        steps.all(|(_, step)| matches!(step, FileStep::Keep))
    }

    /// Each session gets bark's tools from the plugin, and from nothing else.
    fn is_in(&self) -> bool {
        self.has_plugin() && matches!(&self.servers, ServerStep::Go(cuts) if cuts.is_empty())
    }

    /// Whether anything is in the way, as far as that is seen without writing: of more than one thing the first. It is
    /// asked before the first change, and when the plan is only shown.
    fn can_be_done(&self) -> Result<(), String> {
        let refuses = |blocker: &Blocker| blocker.refusal();
        if let Some(blocker) = may_be_too_old() {
            return Err(blocker.refusal());
        }
        match &self.servers {
            ServerStep::Blocked(blocker) => return Err(blocker.refusal()),
            ServerStep::Go(cuts) => {
                for (cut, _) in cuts {
                    cut.can_be_done().as_ref().map_err(refuses)?;
                }
            }
        }
        for (part, step) in &self.plugin {
            match step {
                FileStep::Keep => {}
                FileStep::Blocked(blocker) => return Err(blocker.refusal()),
                FileStep::Add | FileStep::Replace(..) => {
                    let can = can_write_beside(&self.files.of(*part));
                    can.as_ref().map_err(refuses)?;
                }
            }
        }
        Ok(())
    }

    /// When nothing is to do.
    fn already(&self) -> String {
        let is_in = self
            .off
            .as_deref()
            .unwrap_or("bark is already in OpenCode.\n");
        format!("{is_in}{}", waking(&self.files.switch, self.is_off()))
    }

    /// What `--write` would do, and how `setup` ends with that. What `--write` would refuse is refused here too: nobody
    /// shall say yes to a plan that then fails.
    fn shown(&self) -> Result<(String, u8), String> {
        if self.is_done() {
            return Ok((self.already(), NOTHING_TO_DO));
        }
        self.can_be_done()?;
        if self.is_in() {
            let plan = "bark is in OpenCode, and nobody has said yet whether it may wake a session. Nothing has changed yet.";
            return Ok((format!("{plan}\n\n{}", self.will_wake()), 0));
        }
        let (needs, mut plan) = match self.has_plugin() {
            true => (
                "a change",
                format!(
                    "The plugin is there already, in {}.\n",
                    shown::path(&self.files.plugin())
                ),
            ),
            false => ("a plugin", self.shows_plugin()),
        };
        if let ServerStep::Go(cuts) = &self.servers {
            for (cut, other) in cuts {
                let starts = other.map(|(now, _)| format!(" {now}, and"));
                plan += &format!(
                    "\nThe server `bark` in {}{} would go: with it, a second bark runs for each folder. bark takes it \
                    out itself, and keeps the file as it is now in {}.\n",
                    shown::path(&cut.file),
                    starts.unwrap_or_default(),
                    shown::path(&cut.copy())
                );
            }
            if let Some(waits) = still_waits(cuts, "have") {
                plan += &format!(
                    "\n{waits} once the plugin is in. So first tell OpenCode in that folder: \"Read your bark inbox.\"\n"
                );
            }
        }
        let plan = format!(
            "bark needs {needs} in OpenCode. Nothing has changed yet.\n\n{plan}\n{}",
            self.will_wake()
        );
        Ok((plan, 0))
    }

    /// What the files do, and what becomes of those that are there. Not the files themselves: they are longer than what
    /// `bark setup` takes from a part.
    fn shows_plugin(&self) -> String {
        let folder = shown::path(&self.files.plugin());
        let mut plan = format!("It is two files in {folder}, which OpenCode loads by itself:\n\n");
        for (part, step) in &self.plugin {
            plan += match part {
                Part::Service => {
                    "- `server.js` gives each session the tools of bark, and starts a turn when mail comes"
                }
                Part::Window => "- `tui.js` tells the other one which session a window shows",
            };
            plan += &match step {
                FileStep::Keep => ". It is there already".into(),
                FileStep::Replace(now, _) => format!(
                    ". It would take the place of the one of bark that is there now, which {now}"
                ),
                _ => String::new(),
            };
            plan.push('\n');
        }
        plan + "\n`bark-opencode setup --files` shows them whole.\n"
    }

    fn will_wake(&self) -> String {
        let switch = &self.files.switch;
        match switch.stays_off() {
            true => waking(switch, false),
            false => switch.will_wake(),
        }
    }

    /// The plugin first, so that there is no moment in which a session has no bark. Waking comes last, when bark is in. It
    /// is turned on where nobody has said yes or no, or with `wake`.
    fn carry_out(&self, wake: bool) -> Result<String, String> {
        let switch = &self.files.switch;
        if wake && let Some(why) = switch.stays() {
            return Err(format!("{} {why}{NOTHING}", switch.shown()));
        }
        if self.is_done() {
            let mut again = "";
            if wake {
                switch.turn(true).map_err(|error| error.to_string())?;
                if !self.is_off() {
                    again = AFTER_ITS_TURN;
                }
            }
            return Ok(format!("{}{again}", self.already()));
        }
        if found().is_none() {
            return Err(format!(
                "`opencode` is not on the PATH{NOTHING}. Is OpenCode installed?"
            ));
        }
        self.can_be_done()?;
        let mut said = match self.is_in() {
            true => "bark is already in OpenCode.\n",
            false => {
                "bark is in OpenCode now. A window that is open now has it in a few seconds.\n"
            }
        }
        .to_owned();
        let mut has_changed = false;
        for (part, step) in &self.plugin {
            if matches!(step, FileStep::Keep) {
                continue;
            }
            put(&self.files.of(*part), &text(*part, &self.bark), 0o600).map_err(|why| {
                match has_changed {
                    false => format!("{why}{NOTHING}"),
                    true => format!(
                        "{why}. Only a part of the plugin is in: run `bark setup opencode --write` again"
                    ),
                }
            })?;
            has_changed = true;
            if let FileStep::Replace(_, was) = step {
                said += &format!("It took the place of a file of bark that {was}.\n");
            }
        }
        if let ServerStep::Go(cuts) = &self.servers {
            let waits = still_waits(cuts, "had");
            for (cut, other) in cuts {
                let file = shown::path(&cut.file);
                // The same once more, if somebody writes there meanwhile.
                let again = |now: &Settings| match ServerStep::of(slice::from_ref(now), &self.bark)
                {
                    ServerStep::Blocked(blocker) => Err(blocker),
                    ServerStep::Go(cuts) => Ok(cuts.into_iter().next().map(|(cut, _)| cut)),
                };
                let copy = Cut::carry_out(&cut.file, again).map_err(|why| {
                    format!(
                        "{why}. The plugin is in, and the server `bark` is still in {file}, so a second bark runs for \
                        each folder: take the server out by hand, or run `bark setup opencode --write` again"
                    )
                })?;
                let Some(copy) = copy else {
                    continue;
                };
                let started = other.map(|(_, was)| format!(", which {was},"));
                said += &format!(
                    "The server `bark`{} is gone from {file}: the plugin does its work. The file from before is {copy}.\n",
                    started.unwrap_or_default()
                );
            }
            if let Some(waits) = waits {
                said += &format!(
                    "{waits} any more: ask whoever sent it to send it again. `bark log` names them.\n"
                );
            }
        }
        let turned = match wake {
            true => switch.turn(true),
            false => switch.turn_on_if_unsaid(),
        };
        turned.map_err(|error| format!("bark is in OpenCode, but wakes no session: {error}"))?;
        said += &waking(switch, false);
        if self.is_in() && switch.stands() == Waking::On {
            said += AFTER_ITS_TURN;
        }
        Ok(said)
    }
}

/// What is to say of mail in a mailbox of a server that goes: each session has its own with the plugin.
fn still_waits<T>(cuts: &[T], have: &str) -> Option<String> {
    let names = match cuts.is_empty() {
        true => Vec::new(),
        false => shared_with_mail(OPENCODE.word),
    };
    (!names.is_empty()).then(|| {
        format!(
            "Mail still waits in {}, a mailbox that all sessions of OpenCode in one folder {have} together. No session sees it",
            names.join(" and in ")
        )
    })
}

impl FileStep {
    fn of(files: &Files, part: Part, bark: &str) -> Result<Self, Unread> {
        let file = files.of(part);
        let is_other = |its: &Its| its.bark.as_deref().is_some_and(|its| its != bark);
        Ok(match files.lies(part)? {
            Lies::Nothing => Self::Add,
            Lies::Foreign => Self::Blocked(not_written(&file)),
            Lies::Own { its, .. } if its.is_now && !is_other(&its) => Self::Keep,
            // As with the settings: a file in the place of the link would come apart from what it leads to.
            Lies::Own { is_link: true, .. } => Self::Blocked(Blocker {
                what: format!("{} is a link", shown::path(&file)),
                then: format!("take it away{AGAIN}"),
            }),
            Lies::Own { its, .. } if is_other(&its) => {
                Self::Replace("starts another bark", "started another bark")
            }
            Lies::Own { .. } => Self::Replace("has an older text", "had an older text"),
        })
    }
}

impl ServerStep {
    /// The first thing that is in the way, or what goes.
    fn of(settings: &[Settings], bark: &str) -> Self {
        let mut cuts = Vec::new();
        for settings in settings {
            let file = &settings.file;
            let own: Vec<_> = settings.servers().collect();
            let mut other = None;
            for server in &own {
                let entry = match &server.entry {
                    Err(why) => return Self::Blocked(not_barks(file, server.path, why)),
                    Ok(entry) => entry,
                };
                if let Some(more) = entry.more() {
                    return Self::Blocked(Blocker {
                        what: format!(
                            "the server `bark` in {} has {more}, which bark's plugin would not keep",
                            shown::path(file)
                        ),
                        then: format!("`bark setup opencode --remove` takes it out{AGAIN}"),
                    });
                }
                if !Path::new(&entry.command).is_absolute() {
                    other = Some((
                        "starts a bark without a full path",
                        "started a bark without a full path",
                    ));
                } else if entry.command != bark {
                    other = Some(("starts another bark", "started another bark"));
                }
            }
            if own.is_empty() {
                continue;
            }
            match Cut::of(settings, &own) {
                Ok(cut) => cuts.push((cut, other)),
                Err(blocker) => return Self::Blocked(blocker),
            }
        }
        Self::Go(cuts)
    }
}

/// What its user turned off, if anything: a server `bark`, or one of the two files of the plugin. That also holds for
/// what bark would add now.
fn turned_off(settings: &[Settings], window: Option<&Settings>) -> Option<String> {
    for file in settings {
        let is_off = |server: &Server| server.entry.as_ref().is_ok_and(|entry| entry.off);
        if let Some(server) = file.servers().find(is_off) {
            return Some(format!(
                "bark is turned off in OpenCode: so is the server `bark` under `{}` in {}. `bark setup opencode \
                --remove` takes that server out.\n",
                folder_of(server.path),
                shown::path(&file.file)
            ));
        }
    }
    // The lists count as one, and what comes last there holds.
    let says = |file: &&Settings, id| file.plugin(id);
    let last = settings.iter().rev().find(|file| says(file, ID).is_some());
    let service = last.filter(|file| says(file, ID) == Some(false));
    let window = window.filter(|file| says(file, WINDOW_ID) == Some(false));
    let file = service.or(window)?;
    Some(format!(
        "bark's plugin is turned off in OpenCode: `plugins` in {} leaves it out. To turn it on, take that entry out there.\n",
        shown::path(&file.file)
    ))
}

/// The `opencode` that is started, with its full path.
fn found() -> Option<PathBuf> {
    on_path("opencode", std::env::var_os("PATH").as_deref())
}
