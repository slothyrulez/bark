//! Puts bark into Antigravity, and takes it out again: one server, which `agy mcp` keeps, one hook in a
//! file of Antigravity, and one rule in its settings. All of them belong to somebody else, so whatever is odd stops it, and nothing that they
//! hold is said again.
//!
//! What reads a file here says only what is the matter with it. What follows from that depends on how far the
//! work came, and only `Plan::carry_out` and `remove` know that.

use std::fmt;
use std::fs::{self, File, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use bark_client::received::{ReadRule, Reads, no_rule};
use bark_client::setup::{self, Before, NOTHING, change, checked, is_bark};
use bark_client::{
    NOT_INSTALLED, NOTHING_TO_DO, STATE_READS, is_version, on_path, same_program, shown,
    state_fits, version_of,
};
use serde::Serialize as _;
use serde_json::ser::PrettyFormatter;
use serde_json::{Map, Serializer, Value, json};

use crate::rule;
use crate::wake::{Switch, Waking};

/// In seconds. The hook gives up long before.
const TIMEOUT: u64 = 5;

/// What to do when only the hook is still missing, or still there.
const WRITE_AGAIN: &str = "run `bark setup agy --write` again";
const REMOVE_AGAIN: &str = "run `bark setup agy --remove` again";
/// And where something is in the way that these words do not name.
fn mended(again: &str) -> String {
    format!("when that is mended, {again}")
}

const ALREADY: &str = "bark is already in Antigravity.\n";

/// How far it came, before what to do about that.
const IN_AND_NOT: &str = "The server is in, the hook is not:";
const OUT_AND_NOT: &str = "The server is out, the hook is not:";
/// The rule comes last, and nothing else needs it.
const ALL_BUT_RULE: &str = "All else of bark is in, the rule for received files is not:";
const OUT_BUT_RULE: &str = "All else of bark is out.";
const HAS_TO_GO: &str = "bark has a rule in Antigravity that has to go";
const CANNOT_TELL: &str = ", so bark cannot tell whether the server is in";
const TAKES_OUT: &str = "`agy mcp remove bark` takes it out";

/// Between the name of a file and the number of the process that writes it, before it has that name.
pub const NEW: &str = ".bark-new.";

/// How long `agy` may take to say its version, for `state`, and how much is kept of what it says. Nothing else
/// there waits. A change of this that takes `state` over its time does not build.
const AGENT: Duration = Duration::from_secs(3);
const _: () = assert!(state_fits(&[AGENT]));
const MOST: usize = 16 * 1024;
/// The longest file of Antigravity that `setup` reads, and that it writes: far more than Antigravity keeps there.
/// bark writes the hooks with a line for each part, which makes a file several times as long as it may have been.
const LONGEST: u64 = 64 * 1024 * 1024;

/// What `agent: ` says when there is no Antigravity. Then nothing more is said.
const NOT_FOUND: &str = "not found";

const NOT_ONE: &str = "its `PreInvocation` is not a list of one hook";
const NOT_THIS: &str = "its command is not `exec`, the full path of a `bark-agy`, and `hook`";

type Object = Map<String, Value>;

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    Write,
    /// And turn waking on.
    WriteAndWake,
    /// Only turn waking off.
    NoWake,
    Remove,
}

/// What it says when it is done and how it ends then, or why it is not done.
///
/// A rule of bark's that has to go may open what nobody said yes to, so `--write` takes it out before all else, and nothing that
/// stops the rest stops that. Where it cannot, the rest goes in, and it ends with a fault.
pub fn setup(change: Change, bark: Option<&Path>) -> Result<(String, u8), String> {
    if !matches!(change, Change::Write | Change::WriteAndWake) {
        return steps(change, bark);
    }
    let rule = ReadRule::of(&rule::FORM);
    let settings = folder().ok().filter(|_| rule.is_refused());
    let settings = settings.map(|folder| settings_of(&folder));
    let Some(gone) = settings.and_then(|settings| take_out(&settings, &rule)) else {
        return steps(change, bark);
    };
    match gone {
        Ok(out) => {
            tell(&format!(
                "{out}. Windows that are open now may go by it until they end.\n"
            ));
            let lacks_agy = || matches!(set_up(Change::Show, bark), Ok((_, NOT_INSTALLED)));
            if change == Change::Write && lacks_agy() {
                return Ok((format!("{NO_AGY} Nothing else changed.\n"), NOT_INSTALLED));
            }
            steps(change, bark).map_err(|why| nothing_else(&why))
        }
        Err(why) => {
            let (said, _) = steps(change, bark).map_err(|rest| format!("{rest}. {why}"))?;
            tell(&said);
            Err(why)
        }
    }
}

/// Of a fault after the rule went out.
fn nothing_else(why: &str) -> String {
    let why = why.replacen(NOTHING, ", so nothing else changed", 1);
    why.replacen(". Nothing changed", ". Nothing else changed", 1)
}

fn steps(change: Change, bark: Option<&Path>) -> Result<(String, u8), String> {
    let switch = || Switch::locate().map_err(|why| format!("{why}{NOTHING}"));
    match change {
        Change::NoWake => {
            let off = switch()?.turn_off(true);
            tell(&off.said);
            off.failed.map_or(Ok((String::new(), 0)), Err)
        }
        Change::Remove => {
            // First, whatever becomes of the rest: nobody shall have to mend something before bark stops waking.
            // And said at once: Antigravity may take long, or never answer.
            let off = switch()?.turn_off(false);
            if off.is_news {
                tell(&off.said);
            }
            let settings = settings_of(&folder()?);
            let allowed = allowed(&settings);
            let rest = without_rule(&settings, || set_up(change, bark));
            let (said, code) = match (rest, &off.failed) {
                (Err(why), Some(failed)) => return Err(format!("{failed}. {why}")),
                (rest, _) => rest?,
            };
            let has_more = off.is_news || allowed.is_some();
            let said = said + &allowed.unwrap_or_default();
            if let Some(failed) = off.failed {
                tell(&said);
                return Err(failed);
            }
            // bark shows nothing of what comes with a 4, and here is more to say than that there was nothing.
            Ok((said, if has_more { 0 } else { code }))
        }
        Change::WriteAndWake => {
            let switch = switch()?;
            let own = own_path().ok_or_else(|| format!("bark cannot name this program{NOTHING}"));
            let own = own?;
            // Before the server and the hook, which are not to go in when this cannot.
            let windows = switch.can_turn_on();
            let (windows, says) = windows.map_err(|why| format!("{why}{NOTHING}"))?;
            let not_on = |why: String| {
                let end = if why.ends_with('?') { "" } else { "." };
                format!("{why}{end} Waking is as it was before")
            };
            let (said, code) = set_up(change, bark).map_err(not_on)?;
            tell(&said);
            switch.turn_on(&windows).map_err(not_on)?;
            let all = Files::locate().and_then(|files| Ok(hooks(&files.hooks, LONGEST)?));
            let is_off = |all| matches!(Hook::of(&all), Hook::Own { off: true, .. });
            let has_hook = !all.is_ok_and(is_off);
            Ok((
                says + &switch.turned_on(&windows, &quoted(&own), has_hook),
                code,
            ))
        }
        Change::Show | Change::Write => {
            let (said, code) = set_up(change, bark)?;
            if code == NOT_INSTALLED {
                return Ok((said, code));
            }
            // A part of the plan of its own.
            let line = if change == Change::Show && code == 0 {
                "\n"
            } else {
                ""
            };
            Ok((said + line + &waking(&switch()?), code))
        }
    }
}

/// What is said before the rest is done.
fn tell(said: &str) {
    let _ = io::stdout().write_all(said.as_bytes());
}

/// Whether bark wakes a window, for when nothing about that was asked.
fn waking(switch: &Switch) -> String {
    match switch.stands() {
        Waking::On(_) => "bark wakes an idle Antigravity window when mail comes for it, once its agent has told bark \
            how to reach it. Each time is a turn on your account. `bark-agy setup --write --no-wake` turns that off.\n"
            .into(),
        Waking::Off => "bark does not wake an Antigravity window: it hears of mail at your next prompt. `bark-agy \
            setup --write --wake` turns waking on.\n"
            .into(),
        Waking::Odd(why) => format!(
            "bark does not wake an Antigravity window: {} {why}.\n",
            switch.shown()
        ),
    }
}

/// The command that the agent of a window runs may be allowed there for good, by its user. Antigravity has no
/// command to take that out, and it is the user's own list, so it is only said.
fn allowed(settings: &Path) -> Option<String> {
    let text = read(settings, STATE_READS).ok()??;
    let all = understood(settings, &text).ok()?;
    let allows = all.get("permissions")?.get("allow")?.as_array()?;
    let command = |entry: &Value| {
        let program = entry.as_str()?.strip_prefix("command(")?;
        let program = unquoted(program.strip_suffix(" here)")?)?;
        is_named(&program, "bark-agy").then(|| shown::said(&quoted(&program), true))
    };
    let command = allows.iter().find_map(command)?;
    Some(format!(
        "{} still allows `command({command} here)`, which bark asked for to wake a window. Take it out there by hand.\n",
        shown::path(settings)
    ))
}

/// The server and the hook.
fn set_up(change: Change, bark: Option<&Path>) -> Result<(String, u8), String> {
    let files = Files::locate();
    // Said whatever else is wrong, and also where there is no Antigravity: it needs none to go.
    let goes = match (&files, change) {
        (Ok(files), Change::Show) => RuleStep::going(&files.settings),
        _ => None,
    };
    let goes = goes.map(|goes| format!("{HAS_TO_GO}. Nothing has changed yet.\n\n{goes}"));
    let not_installed = || match &goes {
        Some(goes) => (format!("{goes}\n{NO_AGY}\n"), 0),
        None => (format!("{NO_AGY}\n"), NOT_INSTALLED),
    };
    let named = files.and_then(|files| Ok((files, bark.map(checked).transpose()?)));
    if change == Change::Remove {
        // What is taken out is known without a bark, and without the place of this program.
        return remove(&named?.0);
    }
    let planned = named.and_then(|(files, named)| {
        let own = std::env::current_exe()
            .map_err(|error| format!("this program does not find itself: {error}{NOTHING}"))?;
        let bark = match named {
            Some(bark) => bark,
            None => beside(&own)?,
        };
        let handler = Handler::here(&own)?;
        let plan = Plan::of(&files, &bark, &handler).map_err(Unread::refusal)?;
        Ok(match change {
            Change::Write | Change::WriteAndWake => plan.carry_out().map(|said| (said, 0)),
            // Antigravity itself adds the server, so that needs an `agy`. Only when it shows: asked to change
            // something, it fails over this as over anything else.
            _ if plan.needs_agy() && found().is_none() => Ok(not_installed()),
            _ => plan.shown(),
        })
    });
    match planned {
        // Where it cannot tell what is to do and there is no Antigravity, that is the first thing to say.
        Err(_) if change == Change::Show && found().is_none() => Ok(not_installed()),
        Err(why) | Ok(Err(why)) => {
            if let Some(goes) = &goes {
                tell(&format!("{goes}\n"));
            }
            Err(why)
        }
        Ok(planned) => planned,
    }
}

/// Not "is not installed": somebody may reach theirs in another way.
const NO_AGY: &str = "bark finds no Antigravity: `agy` is not on the PATH.";

/// For a bug report: the version of Antigravity after `agent: `, then how bark's server and its hook stand
/// there. Only sentences from here and the number of the version: the files hold what other servers need, and an
/// error about one names its place. It never fails, and waits for nothing but the one answer of `agy`.
pub fn state(bark: Option<&Path>) -> String {
    let agent = agent();
    // Every machine gets every extension, so this is the usual case. What an Antigravity left behind says nothing.
    if agent == NOT_FOUND {
        return format!("agent: {agent}\n");
    }
    let Ok(files) = Files::locate() else {
        return format!("agent: {agent}\nSettings: not found\n");
    };
    let own = std::env::current_exe().ok();
    // Whether the bark that asks is a program at its place is not for a report to judge.
    let bark = match bark {
        Some(bark) => bark.to_str().map(str::to_owned),
        None => own.as_deref().and_then(|own| beside(own).ok()),
    };
    // `setup` goes by the text of a path. But a report says how things are, and a link to this bark starts it.
    let leads_to = |named: &str, asks: Option<&str>| match asks {
        Some(asks) if named == asks => Some(""),
        Some(asks) if same_program(named, asks) => Some(", by another path"),
        _ => None,
    };
    let too_long = "not looked at, the file is too long";
    let server = match Server::read(&files.servers, bark.as_deref(), STATE_READS) {
        Err(why) if why.too_long => too_long,
        Err(_) => "not understood",
        Ok(Server::Missing) => "missing",
        Ok(Server::Foreign(_)) => "another server has the name",
        Ok(Server::Bark(entry)) => {
            let off = if entry.off { ", turned off" } else { "" };
            match leads_to(&entry.command, bark.as_deref()) {
                Some(path) => &format!("starts this bark{path}{off}"),
                None => "starts another bark than this one",
            }
        }
    };
    let hook = match hooks(&files.hooks, STATE_READS).map(|all| Hook::of(&all)) {
        Err(why) if why.too_long => too_long.to_owned(),
        Err(_) => "not understood".to_owned(),
        Ok(Hook::Missing) => "missing".to_owned(),
        Ok(Hook::Foreign(_)) => "another hook has the name".to_owned(),
        // This program runs, so its file is there to look at.
        Ok(Hook::Own {
            handler,
            as_now,
            off,
            ..
        }) => {
            let own = own.as_deref().and_then(Path::to_str);
            let off = if off { ", turned off" } else { "" };
            match leads_to(&handler.program, own).filter(|_| as_now) {
                Some(path) => format!("as `bark setup agy` makes it{path}{off}"),
                None => format!("not as `bark setup agy` makes it{off}"),
            }
        }
    };
    let waking = match Switch::locate().map(|switch| switch.stands()) {
        Ok(Waking::On(windows)) if windows.have_given_up() => {
            "on, but a session does not take the line"
        }
        Ok(Waking::On(_)) => "on",
        Ok(Waking::Off) => "off",
        Ok(Waking::Odd(_)) | Err(_) => "not understood",
    };
    let rule = match hooks(&files.settings, STATE_READS) {
        Err(why) if why.too_long => too_long,
        Err(_) => "not understood",
        Ok(all) => ReadRule::of(&rule::FORM).look(&all).word(),
    };
    format!(
        "agent: {agent}\nServer: {server}\nHook: {hook}\nWaking: {waking}\nRule for received files: {rule}\n"
    )
}

/// For `bark status`: whether windows can read what other agents sent, where bark's server is in Antigravity. A rule that has to go
/// is said wherever it is. Of the same settings as `setup`, so that the two cannot say different things.
pub fn reads() -> Option<Reads> {
    let files = Files::locate().ok()?;
    let reads = RuleStep::of(&files.settings).reads;
    if reads == Reads::HasToGo {
        return Some(reads);
    }
    let server = Server::read(&files.servers, None, STATE_READS).ok()?;
    matches!(server, Server::Bark(_)).then_some(reads)
}

/// The version that `agy --version` prints, `1.6.4` and nothing else, or why there is none. Only a line that is a
/// version as a whole counts: a number somewhere in what Antigravity prints may be anything, and so may the start
/// of a line that was cut.
fn agent() -> String {
    let Ok(mut agy) = antigravity() else {
        return NOT_FOUND.into();
    };
    let version = version_of(agy.arg("--version"), AGENT, MOST, |said| {
        said.lines().find(|line| is_version(line))
    });
    version.unwrap_or_else(|why| why.word.into())
}

fn remove(files: &Files) -> Result<(String, u8), String> {
    let has_agy = found().is_some();
    // Both are read before anything changes.
    let server = Server::read(&files.servers, None, LONGEST);
    let too_long = match &server {
        // `agy` itself may have made it so long when it added bark. The hook goes all the same.
        Err(why) if why.too_long => Some(by_hand(&files.servers, &why.why, has_agy)),
        _ => None,
    };
    let server = match server {
        Err(_) if too_long.is_some() => Server::Missing,
        server => server.map_err(Unread::refusal)?,
    };
    let hook = Hook::of(&hooks(&files.hooks, LONGEST).map_err(Unread::refusal)?);
    // Only what is bark's goes. What somebody else has under its name stays, and it is said.
    let mut stays = String::new();
    // What a bark has more than bark writes. Somebody set that, and it goes with the entry. The keys, never what
    // they hold.
    let mut had = None;
    let mut has_server = false;
    match server {
        Server::Bark(entry) => {
            has_server = true;
            let more = entry.more.join(" and ");
            had = (!more.is_empty())
                .then(|| format!("The server had {more}, which bark does not write"));
        }
        Server::Missing => {}
        Server::Foreign(why) => stays.push_str(&not_barks(&files.servers, why).stays()),
    }
    let has_hook = match hook {
        Hook::Own { .. } => true,
        Hook::Missing => false,
        Hook::Foreign(why) => {
            stays.push_str(&not_written(&files.hooks, why).stays());
            false
        }
    };
    // What nobody takes out here, and why.
    let left = too_long.or_else(|| {
        (has_server && !has_agy).then(|| {
            format!(
                "`agy` is not on the PATH, and only Antigravity takes a server out: the one of bark is still in {}. \
                Take it out there by hand, or run this again where there is an `agy`",
                shown::path(&files.servers)
            )
        })
    });
    let asks_agy = has_server && has_agy;
    // Both are looked at before the first of them changes.
    if asks_agy {
        let can = linked(&files.servers, None).map_or(Ok(()), Err);
        let can = can.and_then(|()| can_write_beside(&files.servers));
        can.map_err(|blocker| blocker.refusal())?;
    }
    if has_hook {
        can_rewrite(&files.hooks, None).map_err(|blocker| blocker.refusal())?;
    }
    if asks_agy {
        let ran = through_agy(&files.servers, None)?;
        if !(ran.well && matches!(ran.server, Ok(Server::Missing | Server::Foreign(_)))) {
            return Err(removed(files, &ran, had.as_deref()));
        }
    }
    if has_hook {
        rewrite(&files.hooks, None, &mended(REMOVE_AGAIN)).map_err(|Blocker { what, then }| {
            let had = had.as_ref().map(|had| format!(". {had}"));
            if asks_agy {
                format!("{what}. {OUT_AND_NOT} {then}{}", had.unwrap_or_default())
            } else {
                what + NOTHING
            }
        })?;
    }
    if let Some(left) = left {
        let hook = if has_hook {
            "The hook is out"
        } else {
            "Nothing changed"
        };
        let stays = match stays.trim_end() {
            "" => String::new(),
            stays => format!(". {stays}"),
        };
        return Err(format!("{left}. {hook}{stays}"));
    }
    if !has_server && !has_hook {
        return Ok(if has_agy {
            (format!("{NOT_IN}\n{stays}"), 0)
        } else {
            // bark does not show what is said with a 4.
            let code = if stays.is_empty() { NOT_INSTALLED } else { 0 };
            let none = format!("{NO_AGY} {NOTHING_THERE}\n{stays}");
            (none, code)
        });
    }
    // Seen in an open window of Antigravity 1.6.4: the hook was gone at its next prompt, the server stayed.
    let mut said = format!(
        "{GONE} A window that is open now keeps bark's tools until it ends, and is no longer told of mail.\n"
    );
    if let Some(had) = had {
        said.push_str(&format!("{had}.\n"));
    }
    Ok((said + &stays, 0))
}

/// About a file of the servers in which nobody looked whether bark is there. Antigravity asks no question before
/// it takes out what has the name, so whoever does that looks first.
fn by_hand(servers: &Path, why: &str, has_agy: bool) -> String {
    let may = format!("{why}, so a server of bark may still be in it");
    let look = "look at the server `bark` there, and if it is bark's,";
    match linked(servers, None) {
        _ if !has_agy => {
            format!("{may}, and `agy` is not on the PATH: {look} take it out by hand")
        }
        Some(link) => format!("{may}. {}: {look} {}", link.what(), link.then),
        None => format!("{may}: {look} {TAKES_OUT}"),
    }
}

/// What to say of `--remove` when it stops after `agy`, from what is in the two files now. `had` is what is to
/// say about the server that was there: the next run may not find it any more.
fn removed(files: &Files, ran: &Ran, had: Option<&str>) -> String {
    let named = shown::path(&files.hooks);
    let had = had.map(|had| format!(". {had}")).unwrap_or_default();
    let hook = hooks(&files.hooks, LONGEST).map(|all| Hook::of(&all));
    let is_in = |lead: &str| match hook {
        Ok(Hook::Own { .. }) => format!("{lead} in {named}"),
        _ => String::new(),
    };
    let stays = match &hook {
        Ok(Hook::Foreign(why)) => format!(". {}", not_written(&files.hooks, why).stays()),
        _ => String::new(),
    };
    let stays = stays.trim_end();
    let lead = &ran.lead;
    let too_long = match &ran.server {
        Ok(Server::Bark(_)) => {
            let servers = shown::path(&files.servers);
            let hook = is_in(", and the hook");
            return format!("{lead}The server is still in {servers}{hook}{stays}");
        }
        Err(why) if !ran.only_agy_knows() => {
            let hook = is_in(". The hook is still");
            return format!("{lead}{why}{CANNOT_TELL}{had}{hook}{stays}");
        }
        Err(why) => format!("{why}. "),
        Ok(_) => String::new(),
    };
    let lead = format!("{lead}{too_long}");
    match hook {
        Err(why) => format!("{lead}{why}. {OUT_AND_NOT} {}{had}", mended(REMOVE_AGAIN)),
        Ok(Hook::Own { .. }) => format!("{lead}{OUT_AND_NOT} {REMOVE_AGAIN}{had}"),
        Ok(_) => format!("{lead}The server is out{had}{stays}"),
    }
}

/// The files of Antigravity that bark is in.
struct Files {
    servers: PathBuf,
    hooks: PathBuf,
    /// With the permissions. Antigravity itself writes it too.
    settings: PathBuf,
}

impl Files {
    fn locate() -> Result<Self, String> {
        let folder = folder().map_err(|why| format!("{why}{NOTHING}"))?;
        Ok(Self {
            servers: folder.join("mcp_config.json"),
            hooks: folder.join("hooks.json"),
            settings: settings_of(&folder),
        })
    }
}

/// Where Antigravity keeps what its user set. It finds the place through `HOME` alone.
pub fn folder() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let home = home.filter(|home| home.is_absolute());
    let home = home.ok_or("HOME is not a full path")?;
    Ok(home.join(".gemini/config"))
}

fn settings_of(folder: &Path) -> PathBuf {
    folder.with_file_name("antigravity-cli/settings.json")
}

/// This program as `setup` names it in the command of the hook, if it can.
pub fn own_path() -> Option<String> {
    let own = std::env::current_exe().ok()?;
    Some(Handler::here(&own).ok()?.program)
}

/// The bark that lies next to this program, where the installer puts both.
fn beside(own: &Path) -> Result<String, String> {
    let mut bark = own.with_file_name("bark");
    if !bark.is_file() {
        // On a Mac, a program that was started through a link is named by the link.
        bark = own
            .canonicalize()
            .map_or(bark, |real| real.with_file_name("bark"));
    }
    if !bark.is_file() {
        return Err(format!(
            "there is no bark next to this program: {}. Name yours with `--bark`",
            shown::path(&bark)
        ));
    }
    if !runs(&bark) {
        return Err(format!(
            "the bark next to this program cannot be run: {}. Name yours with `--bark`",
            shown::path(&bark)
        ));
    }
    let bark = bark.into_os_string().into_string();
    bark.map_err(|_| format!("the path of bark is not UTF-8{NOTHING}"))
}

/// Something that stops a change, and that somebody has to see to.
struct Blocker {
    what: String,
    /// What somebody does about it.
    then: String,
}

impl Blocker {
    /// What it is, at the start of a sentence.
    fn what(&self) -> String {
        let mut letters = self.what.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        first.into_iter().chain(letters).collect()
    }

    /// For `--remove`, which takes out only what is bark's.
    fn stays(&self) -> String {
        format!(
            "{} and stays: take it out by hand if it shall go.\n",
            self.what()
        )
    }

    fn refusal(&self) -> String {
        format!("{}{NOTHING}: {}", self.what, self.then)
    }
}

/// About a server `bark` that starts no bark.
fn not_barks(servers: &Path, why: &str) -> Blocker {
    Blocker {
        what: format!(
            "the server `bark` in {} is not bark's ({why})",
            shown::path(servers)
        ),
        then: "give it another name there or take it out by hand, and then run this again".into(),
    }
}

/// About something else under bark's name among the hooks. bark has no way out of that itself, so this names
/// the file and the key.
fn not_written(hooks: &Path, why: &str) -> Blocker {
    let then = "take that key out of the file by hand, or give it another name there, and then run this again";
    Blocker {
        what: format!(
            "the key `bark` in {} holds something that bark did not write ({why})",
            shown::path(hooks)
        ),
        then: then.into(),
    }
}

/// `agy mcp` puts a file of its own where a link was, and whatever the link named keeps the old text.
fn linked(servers: &Path, bark: Option<&str>) -> Option<Blocker> {
    if !servers.is_symlink() {
        return None;
    }
    let (what, by_hand) = match bark {
        Some(_) => ("add", "write the server into"),
        None => ("remove", "take the server out of"),
    };
    Some(Blocker {
        what: format!(
            "{} is a link, and `agy mcp {what}` would put a file of its own in its place",
            shown::path(servers)
        ),
        then: format!(
            "run `agy {}`{} yourself if the link may go, or {by_hand} the file behind the link by hand, and then \
            run this again",
            shown::command(&asked(bark)),
            if can_be_typed(&asked(bark)) {
                String::new()
            } else {
                format!(" ({NOT_TO_TYPE})")
            }
        ),
    })
}

/// A line for a shell is one only as long as nothing in it had to be written out.
fn can_be_typed(args: &[&str]) -> bool {
    args.iter().all(|arg| shown::visible(arg, true) == *arg)
}

const NOT_TO_TYPE: &str =
    "with what a terminal would not show written out, so not to be typed as it stands";

/// What is to say about each of the two that somebody turned off. `whose` they are begins the sentence.
fn turned_off(whose: &str, server: bool, hook: bool, hooks: &Path) -> impl Iterator<Item = String> {
    let server = server
        .then(|| format!("{whose} server is turned off there: `agy mcp enable bark` turns it on"));
    let hook = hook.then(|| {
        format!(
            "{whose} hook is turned off there: `enabled` is false for it in {}",
            shown::path(hooks)
        )
    });
    server.into_iter().chain(hook)
}

/// What is to do, from one look at both files. Without an option it is shown, and `--write` carries it out, so
/// the two cannot say different things.
struct Plan<'a> {
    files: &'a Files,
    bark: &'a str,
    handler: &'a Handler,
    server: ServerStep,
    hook: HookStep,
    rule: RuleStep,
}

/// The rule that lets sessions read what other agents sent. It never stands in the way of the rest.
struct RuleStep {
    rule: ReadRule,
    does: Does,
    /// What is to say about rules of somebody else, and why there is none of bark's.
    notes: String,
    reads: Reads,
}

enum Does {
    Nothing,
    GoesIn,
    /// It is there, and bark gives none now.
    GoesOut,
    /// It should, and setup cannot take it out. With the sentence about that.
    Stays(String),
}

impl RuleStep {
    fn of(file: &Path) -> Self {
        let rule = ReadRule::of(&rule::FORM);
        let was = read(file, LONGEST);
        let all = was
            .and_then(|was| Ok((hooks_in(file, was.as_deref())?, was)))
            .map_err(|why| why.why);
        if rule.is_refused() {
            let does = match can_take_out(file, &rule) {
                None => Does::Nothing,
                Some(Ok(())) => Does::GoesOut,
                Some(Err(why)) => Does::Stays(why),
            };
            let reads = match does {
                Does::Nothing => Reads::Asks,
                _ => Reads::HasToGo,
            };
            let all = all.map(|(all, _)| all).unwrap_or_default();
            return Self {
                notes: rule.look(&all).notes(file),
                rule,
                does,
                reads,
            };
        }
        let none = |rule, notes, reads| Self {
            rule,
            does: Does::Nothing,
            notes,
            reads,
        };
        let (all, was) = match all {
            Ok(all) => all,
            Err(why) => return none(rule, no_rule(&why), Reads::Asks),
        };
        let found = rule.look(&all);
        let notes = found.notes(file);
        let can = with_rule(file, was.as_deref(), &rule, true).and_then(|text| {
            let can = text.map(|_| can_write_beside(&place(file)).map_err(|it| it.what));
            can.transpose()
        });
        let reads = Reads::of_found(&found, || can.is_ok());
        match can {
            Ok(None) => none(rule, notes, reads),
            Ok(Some(())) => Self {
                does: Does::GoesIn,
                ..none(rule, notes, reads)
            },
            Err(why) => {
                let text = shown::whole(rule.text());
                let by_hand = format!(
                    "To add it by hand, put this into `allow` of `permissions` there: {text}\n"
                );
                none(rule, no_rule(&why) + &by_hand + &notes, reads)
            }
        }
    }

    /// What `--write` would do about the rule, if anything.
    fn plan(&self, file: &Path) -> Option<String> {
        match &self.does {
            Does::Nothing => None,
            Does::GoesIn | Does::GoesOut => Some(self.rule.plan(file)),
            Does::Stays(why) => Some(format!("bark cannot take it out itself: {why}\n")),
        }
    }

    fn has_to_go(&self) -> bool {
        matches!(self.does, Does::GoesOut | Does::Stays(_))
    }

    /// All that is to say about a rule that has to go, for where nothing is said about the rest.
    fn going(file: &Path) -> Option<String> {
        let step = Self::of(file);
        let plan = step.plan(file).filter(|_| step.has_to_go())?;
        Some(format!("{plan}\n{}", step.notes))
    }
}

/// Whether bark's rule can go from these settings, or why it stays there. `None` where it is not in them, or where nobody can
/// look. In a file that is no JSON it is found by its letters: Antigravity may understand more than bark does.
fn can_take_out(file: &Path, rule: &ReadRule) -> Option<Result<(), String>> {
    let was = read(file, LONGEST).ok()??;
    let can = match hooks_in(file, Some(&was)) {
        Ok(all) if !rule.look(&all).is_there => return None,
        Ok(_) => with_rule(file, Some(&was), rule, false).and_then(|_| {
            let can = can_write_beside(&place(file));
            can.map_err(|it| it.what)
        }),
        Err(why) => {
            let text = String::from_utf8_lossy(&was);
            let plain = Value::from(rule.text()).to_string();
            let has = !rule.text().is_empty()
                && (text.contains(&plain) || text.contains(&as_numbers(&plain)));
            if !has {
                return None;
            }
            Err(why.why)
        }
    };
    Some(can.map_err(|why| {
        let (file, text) = (shown::path(file), shown::whole(rule.text()));
        format!("{why}. The rule of bark's stays in {file}: take it out there by hand. {text}")
    }))
}

/// Takes the rule out and says so, or why it stays. `None` where it was not there.
fn take_out(file: &Path, rule: &ReadRule) -> Option<Result<String, String>> {
    if let Err(why) = can_take_out(file, rule)? {
        return Some(Err(why));
    }
    match rewrite_rule(file, rule, false) {
        Ok(false) => None,
        Ok(true) => Some(Ok(format!(
            "bark's rule for received files is out of {}",
            shown::path(file)
        ))),
        // Something came between. It is said as it is now.
        Err(why) => can_take_out(file, rule)?.err().or(Some(why)).map(Err),
    }
}

/// The settings with the rule or without it, in the form that they have, or `None` if they stay as they are.
///
/// bark writes the whole file, so all else in it has to come back to the letter. What it was read to hold, written once more,
/// shows whether it would: a long number, a key that is there twice or a list on one line does not. Then nothing is written.
fn with_rule(
    file: &Path,
    was: Option<&[u8]>,
    rule: &ReadRule,
    puts: bool,
) -> Result<Option<String>, String> {
    let mut all = hooks_in(file, was)?;
    let is_new = match puts {
        true => rule.put(&mut all),
        false => rule.take(&mut all),
    };
    if !is_new {
        return Ok(None);
    }
    let form = was.map_or(Written::USUAL, Written::of);
    if let Some(was) = was
        && rendered(file, &hooks_in(file, Some(was))?, form)?.as_bytes() != was
    {
        return Err(format!(
            "bark would change more in {} than its rule, as it does not write JSON in the way that is there",
            shown::path(file)
        ));
    }
    rendered(file, &all, form).map(Some)
}

/// Puts the rule into the settings, or takes it out, and says whether that changed anything. They are read here and now, and
/// whoever saves them meanwhile loses nothing.
fn rewrite_rule(file: &Path, rule: &ReadRule, puts: bool) -> Result<bool, String> {
    let place = place(file);
    let kept = change(&place, LONGEST, |was| {
        let had = rule.look(&hooks_in(file, was)?).is_there;
        let Some(text) = with_rule(file, was, rule, puts)? else {
            return Ok(None);
        };
        let before = match (was, copy(&place)) {
            (Some(was), Some(copy)) if !had => Some(Before::of(copy, &place, was)?),
            _ => None,
        };
        Ok(Some((text, before)))
    })?;
    let has_changed = kept.is_some();
    if let Some(Some(before)) = kept {
        before.stays();
    }
    Ok(has_changed)
}

/// For `--remove`: takes the rule out too, and `rest` does all else. The rule comes last, as the rest may stop before anything
/// changes. But one that has to go goes first, and where there is no `agy` it goes whatever becomes of the rest: only the user can
/// take the server out then, and does not run this again.
fn without_rule(
    file: &Path,
    rest: impl FnOnce() -> Result<(String, u8), String>,
) -> Result<(String, u8), String> {
    let rule = ReadRule::of(&rule::FORM);
    let mut gone = rule.is_refused().then(|| take_out(file, &rule)).flatten();
    let rest = rest();
    if gone.is_none() && (rest.is_ok() || found().is_none()) {
        gone = take_out(file, &rule);
    }
    let (said, code) = match (rest, gone.as_ref()) {
        (Ok(rest), _) => rest,
        (Err(why), None) => return Err(why),
        (Err(why), Some(Ok(out))) => return Err(format!("{}. {out}", nothing_else(&why))),
        (Err(why), Some(Err(stays))) => return Err(format!("{why}. {stays}")),
    };
    let is_out = match gone {
        None => false,
        Some(Ok(_)) => true,
        Some(Err(why)) => return Err(format!("{OUT_BUT_RULE} But {why}")),
    };
    // What is still there.
    let stays = match read(file, LONGEST) {
        Ok(was) if was.as_deref().is_none_or(is_empty) => String::new(),
        was => {
            let all = was.and_then(|was| hooks_in(file, was.as_deref()));
            match all {
                Ok(all) => rule.look(&all).stays(file),
                Err(why) => {
                    format!("{why}, so bark cannot tell whether a rule of bark's is in it.\n")
                }
            }
        }
    };
    let was_there = said.starts_with(GONE);
    let mut said = said;
    if !stays.is_empty() {
        // Something of bark's may be there, so nobody is told that nothing of it is left.
        for (all, some) in SOME_LEFT {
            said = said.replacen(all, some, 1);
        }
    }
    if is_out && !was_there {
        // The first line says that nothing else was there, and what stays of somebody else comes after it.
        let rest = said.split_once('\n').map_or("", |(_, rest)| rest);
        let file = shown::path(file);
        let first = format!(
            "bark's rule for received files is out of {file}. No server and no hook of bark was there.\n"
        );
        return Ok((first + rest + &stays, 0));
    }
    // bark shows nothing of what comes with a 4.
    let code = if stays.is_empty() { code } else { 0 };
    Ok((said + &stays, code))
}

/// What `--remove` says first when bark was there.
const GONE: &str = "bark is no longer in Antigravity.";
const NOT_IN: &str = "bark is not in Antigravity.";
const NOTHING_THERE: &str = "Nothing of bark is in its settings.";
/// What it says in place of these where a rule stays that may be bark's.
const SOME_LEFT: [(&str, &str); 3] = [
    (GONE, "bark's server and hook are out of Antigravity."),
    (NOT_IN, "bark has no server and no hook in Antigravity."),
    (
        NOTHING_THERE,
        "No server and no hook of bark is in its settings.",
    ),
];

enum ServerStep {
    Keep {
        off: bool,
        /// The keys that it has and that this program does not check.
        unchecked: Vec<String>,
    },
    Add,
    /// With what the entry starts that is there now.
    Replace(&'static str),
    Blocked(Blocker),
}

enum HookStep {
    Keep {
        off: bool,
    },
    Write {
        /// What kind of hook of bark is there now, if one is.
        replaces: Option<String>,
        off: bool,
    },
    Blocked(Blocker),
}

impl HookStep {
    fn is_off(&self) -> bool {
        matches!(
            self,
            Self::Keep { off: true } | Self::Write { off: true, .. }
        )
    }

    /// The error is what it could not read.
    fn of(file: &Path, handler: &Handler) -> Result<Self, Unread> {
        Ok(match Hook::of(&hooks(file, LONGEST)?) {
            Hook::Foreign(why) => Self::Blocked(not_written(file, why)),
            Hook::Missing => Self::Write {
                replaces: None,
                off: false,
            },
            Hook::Own {
                handler: its,
                timeout,
                as_now,
                off,
            } => {
                // One without a `timeout` has the one of Antigravity.
                let mut kinds = Vec::new();
                if its != *handler {
                    kinds.push("for this program in another place");
                }
                if timeout != Some(TIMEOUT) {
                    kinds.push("with another `timeout`");
                }
                if kinds.is_empty() && !as_now {
                    kinds.push("in another form");
                }
                if kinds.is_empty() {
                    Self::Keep { off }
                } else {
                    let replaces = Some(kinds.join(" and "));
                    Self::Write { replaces, off }
                }
            }
        })
    }
}

impl<'a> Plan<'a> {
    /// The error is what it could not read.
    fn of(files: &'a Files, bark: &'a str, handler: &'a Handler) -> Result<Self, Unread> {
        let servers = &files.servers;
        let server = match Server::read(servers, Some(bark), LONGEST)? {
            Server::Foreign(why) => ServerStep::Blocked(not_barks(servers, why)),
            Server::Bark(entry) if entry.is_this => ServerStep::Keep {
                off: entry.off,
                unchecked: entry.unchecked,
            },
            Server::Bark(entry) if !entry.more.is_empty() => ServerStep::Blocked(Blocker {
                what: format!(
                    "the server `bark` in {} starts {} and has {}, which `agy mcp add` would not keep",
                    shown::path(servers),
                    entry.starts(),
                    entry.more.join(" and ")
                ),
                then: "`bark setup agy --remove` takes it out".into(),
            }),
            server => match (linked(servers, Some(bark)), server) {
                (Some(link), _) => ServerStep::Blocked(link),
                (None, Server::Bark(entry)) => ServerStep::Replace(entry.starts()),
                (None, _) => ServerStep::Add,
            },
        };
        Ok(Self {
            hook: HookStep::of(&files.hooks, handler)?,
            rule: RuleStep::of(&files.settings),
            files,
            bark,
            handler,
            server,
        })
    }

    fn blockers(&self) -> impl Iterator<Item = &Blocker> {
        let server = match &self.server {
            ServerStep::Blocked(blocker) => Some(blocker),
            _ => None,
        };
        let hook = match &self.hook {
            HookStep::Blocked(blocker) => Some(blocker),
            _ => None,
        };
        server.into_iter().chain(hook)
    }

    /// Whether anything is in the way, as far as that is seen without writing: of two things the first. It is
    /// asked before the first change, and when the plan is only shown.
    fn can_be_done(&self) -> Result<(), String> {
        if let Some(blocker) = self.blockers().next() {
            return Err(blocker.refusal());
        }
        let mut can = Ok(());
        if self.needs_agy() {
            can = can_write_beside(&self.files.servers);
        }
        if let HookStep::Write { .. } = self.hook {
            can = can.and_then(|()| can_rewrite(&self.files.hooks, Some(self.handler)));
        }
        can.map_err(|blocker| blocker.refusal())
    }

    /// Antigravity itself adds the server, so whatever is to do about that needs an `agy`, also after somebody
    /// has seen to what stops it. The hook is a file, and is written without one.
    fn needs_agy(&self) -> bool {
        !matches!(self.server, ServerStep::Keep { .. })
    }

    fn is_done(&self) -> bool {
        self.lacks_only_the_rule() && matches!(self.rule.does, Does::Nothing)
    }

    /// Or nothing at all.
    fn lacks_only_the_rule(&self) -> bool {
        matches!(
            (&self.server, &self.hook),
            (ServerStep::Keep { .. }, HookStep::Keep { .. })
        )
    }

    /// What somebody turned off stays off, and is said.
    fn notes(&self) -> String {
        let server_off = matches!(self.server, ServerStep::Keep { off: true, .. });
        let notes = turned_off("Its", server_off, self.hook.is_off(), &self.files.hooks);
        let notes: String = notes.map(|note| note + ".\n").collect();
        notes + &self.rule.notes
    }

    /// What is to say about a server of this bark that has keys which this program does not check: Antigravity
    /// leaves out an entry over a value of the wrong kind in one of them, and which keys those are changes with
    /// its versions. So nothing is promised about such an entry.
    fn unchecked(&self) -> Option<String> {
        let ServerStep::Keep { unchecked, .. } = &self.server else {
            return None;
        };
        let (named, more) = unchecked.split_at(unchecked.len().min(5));
        let more = match more.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        (!named.is_empty()).then(|| {
            format!(
                "with {}{more}, which setup does not check. `agy mcp list` shows whether Antigravity takes it.\n",
                named.join(", ")
            )
        })
    }

    /// When nothing is to do.
    fn already(&self) -> String {
        let notes = self.notes();
        match self.unchecked() {
            Some(unchecked) => format!("bark's server is there, {unchecked}{notes}"),
            None => format!("{ALREADY}{notes}"),
        }
    }

    /// What `--write` would do, and how `setup` ends with that. What `--write` would refuse is refused here too:
    /// nobody shall say yes to a plan that then fails.
    fn shown(&self) -> Result<(String, u8), String> {
        self.can_be_done()?;
        if self.is_done() {
            return Ok((self.already(), NOTHING_TO_DO));
        }
        let notes = match self.notes() {
            notes if notes.is_empty() => notes,
            notes => format!("\n{notes}"),
        };
        let (servers, hooks) = (
            shown::path(&self.files.servers),
            shown::path(&self.files.hooks),
        );
        let args = asked(Some(self.bark));
        let add = shown::command(&args);
        let typed = if can_be_typed(&args) {
            String::new()
        } else {
            format!(", {NOT_TO_TYPE}")
        };
        let adds =
            format!("The server{typed}:\n\nagy {add}\n\nAntigravity keeps it in {servers}.\n");
        let server = match &self.server {
            ServerStep::Add => adds,
            ServerStep::Replace(starts) => format!(
                "{adds}It would replace the server `bark` that is there now, which starts {starts}.\n"
            ),
            _ => match self.unchecked() {
                Some(unchecked) => {
                    format!("The server is there already, in {servers}, {unchecked}")
                }
                None => format!("The server is there already, in {servers}.\n"),
            },
        };
        let hook = match &self.hook {
            HookStep::Write { replaces, .. } => {
                let entry = json!({"bark": {"PreInvocation": self.handler.render()}});
                let entry = shown::json(&format!("{entry:#}"));
                let replaces = replaces.as_ref().map(|kind| {
                    format!("\nIt would replace a hook of bark {kind} that is there now.\n")
                });
                let replaces = replaces.unwrap_or_default();
                format!("The hook, in {hooks}:\n\n{entry}\n{replaces}")
            }
            _ => format!("The hook is there already, in {hooks}.\n"),
        };
        let rule = self.rule.plan(&self.files.settings);
        let goes = self.rule.has_to_go();
        let (first, rest) = match rule {
            // What is there already is nothing to say yes to.
            Some(rule) if self.lacks_only_the_rule() => match goes {
                true => (HAS_TO_GO.into(), rule),
                false => ("bark needs a rule in Antigravity".into(), rule),
            },
            Some(rule) if goes => (
                format!("{HAS_TO_GO}, and needs a server and a hook there"),
                format!("{rule}\n{server}\n{hook}"),
            ),
            Some(rule) => (
                "bark needs a server, a hook and a rule in Antigravity".into(),
                format!("{server}\n{hook}\n{rule}"),
            ),
            None => (
                "bark needs a server and a hook in Antigravity".to_owned(),
                format!("{server}\n{hook}"),
            ),
        };
        let plan = format!("{first}. Nothing has changed yet.\n\n{rest}{notes}");
        Ok((plan, 0))
    }

    /// What to say of `--write` when it stops after `agy`, from what is in the two files now. `replaced` is what
    /// is to say about the server that was there, when this bark's is in its place.
    fn added(&self, ran: &Ran, hook: &Result<HookStep, Unread>, replaced: Option<&str>) -> String {
        let lead = &ran.lead;
        let started = match self.server {
            ServerStep::Replace(started) => Some(started),
            _ => None,
        };
        let (too_long, server_off) = match (&ran.server, started) {
            (Ok(Server::Bark(entry)), _) if entry.is_this => (String::new(), entry.off),
            (Ok(Server::Bark(_)), _) | (Ok(_), None) => {
                return format!("{lead}The server is not in");
            }
            (Ok(_), Some(started)) => {
                return format!(
                    "{lead}The server is not in, and the one that was there, which started {started}, is gone"
                );
            }
            (Err(why), _) if ran.only_agy_knows() => (format!("{why}. "), false),
            (Err(why), started) => {
                let was = started.map(|it| format!(". The one that was there started {it}"));
                return format!("{lead}{why}{CANNOT_TELL}{}", was.unwrap_or_default());
            }
        };
        let lead = format!("{lead}{too_long}");
        // Nothing is to do again with a file that nobody can look into.
        let back = (!too_long.is_empty())
            .then(|| "`agy mcp remove bark` takes the server out again".to_owned());
        let then = |then: &str| back.clone().unwrap_or_else(|| then.into());
        let far = match hook {
            Ok(HookStep::Keep { .. }) => {
                let back = back.as_ref().map(|back| format!(": {back}"));
                format!(
                    "The server is in, and so is the hook{}",
                    back.unwrap_or_default()
                )
            }
            Ok(HookStep::Write { replaces: None, .. }) => {
                format!("{IN_AND_NOT} {}", then(WRITE_AGAIN))
            }
            Ok(HookStep::Write { .. }) => format!(
                "The server is in, the hook is not as bark writes it now: {}",
                then(WRITE_AGAIN)
            ),
            Ok(HookStep::Blocked(blocker)) => {
                format!("{}. {IN_AND_NOT} {}", blocker.what(), then(&blocker.then))
            }
            Err(why) => format!("{why}. {IN_AND_NOT} {}", then(&mended(WRITE_AGAIN))),
        };
        let hook_off = hook.as_ref().is_ok_and(HookStep::is_off);
        let off = turned_off("The", server_off, hook_off, &self.files.hooks);
        let more = replaced.map(str::to_owned).into_iter().chain(off);
        lead + &far + &more.map(|it| format!(". {it}")).collect::<String>()
    }

    /// The rule last: nothing else needs it, and it is of no use without them. One that has to go is no matter of this: `setup` has
    /// seen to it before.
    fn carry_out(mut self) -> Result<String, String> {
        self.can_be_done()?;
        let settings = self.files.settings.as_path();
        let does = std::mem::replace(&mut self.rule.does, Does::Nothing);
        let is_alone = self.lacks_only_the_rule();
        let said = self.carry_out_the_rest()?;
        if !matches!(does, Does::GoesIn) {
            return Ok(said);
        }
        rewrite_rule(settings, &self.rule.rule, true)
            .map_err(|why| format!("{why}. {ALL_BUT_RULE} {}", mended(WRITE_AGAIN)))?;
        if !is_alone {
            return Ok(said);
        }
        let rest = said.strip_prefix(ALREADY).unwrap_or(&said);
        Ok(format!(
            "bark's rule for received files is in Antigravity now. Start windows that are open now again: they do not go by it \
            yet.\n{rest}"
        ))
    }

    /// The server first: a hook without it would tell about mail that no tool can read.
    fn carry_out_the_rest(&mut self) -> Result<String, String> {
        if self.is_done() {
            return Ok(self.already());
        }
        let adds = matches!(self.server, ServerStep::Add | ServerStep::Replace(_));
        // Said also when it stops half way: the next run finds this bark there, and nothing to tell.
        let replaced_server = match self.server {
            ServerStep::Replace(started) => Some(format!(
                "It replaced the server `bark` that was there, which started {started}"
            )),
            _ => None,
        };
        if adds {
            let ran = through_agy(&self.files.servers, Some(self.bark))?;
            // The hook too, also when it was to stay: it is told as it is now, not as it was before `agy` ran.
            let hook = HookStep::of(&self.files.hooks, self.handler);
            let is_in =
                matches!(&ran.server, Ok(Server::Bark(entry)) if entry.is_this && !entry.off);
            if !(ran.well && is_in) {
                return Err(self.added(&ran, &hook, replaced_server.as_deref()));
            }
            let lost = replaced_server.as_ref().map(|it| format!(". {it}"));
            let lost = lost.unwrap_or_default();
            let half = |what: String, then: &str| format!("{what}. {IN_AND_NOT} {then}{lost}");
            let again = mended(WRITE_AGAIN);
            self.hook = match hook {
                Ok(HookStep::Blocked(blocker)) => return Err(half(blocker.what, &blocker.then)),
                hook => hook.map_err(|why| half(why.into(), &again))?,
            };
            if let HookStep::Write { .. } = self.hook {
                rewrite(&self.files.hooks, Some(self.handler), &again)
                    .map_err(|Blocker { what, then }| half(what, &then))?;
            }
        } else if let HookStep::Write { .. } = self.hook {
            rewrite(&self.files.hooks, Some(self.handler), WRITE_AGAIN)
                .map_err(|blocker| blocker.what + NOTHING)?;
        }
        // Somebody may have set what went on purpose, such as the time limit of the hook.
        let mut replaced = String::new();
        if let Some(server) = replaced_server {
            replaced.push_str(&format!("{server}.\n"));
        }
        if let HookStep::Write {
            replaces: Some(kind),
            ..
        } = &self.hook
        {
            replaced.push_str(&format!(
                "It replaced a hook of bark {kind} that was there.\n"
            ));
        }
        let notes = self.notes();
        if let Some(unchecked) = self.unchecked() {
            return Ok(format!(
                "bark's hook is in Antigravity now.\nbark's server is there, {unchecked}{replaced}{notes}"
            ));
        }
        Ok(format!(
            "bark is in Antigravity now. Start windows that are open now again: they do not have bark's tools \
            yet.\n\
            Antigravity asks before the first call of each tool whether it may call it. After its first call, a \
            window is told at each prompt how much mail is unread.\n{replaced}{notes}"
        ))
    }
}

/// The entry named `bark` among the servers of Antigravity.
enum Server {
    Missing,
    Bark(Entry),
    /// It starts no bark, and why not.
    Foreign(&'static str),
}

impl Server {
    /// `bark` is the one that shall be there. The error is what is the matter with the file.
    fn read(file: &Path, bark: Option<&str>, most: u64) -> Result<Self, Unread> {
        let text = read(file, most)?.unwrap_or_default();
        // `agy mcp` 1.6.4 takes an empty one for one without servers, and writes into it.
        let all = match is_empty(&text) {
            true => Object::new(),
            false => understood(file, &text)?,
        };
        let server = Self::of(&all, bark);
        server.ok_or_else(|| {
            let file = shown::path(file);
            format!("{file} has an `mcpServers` that is not an object").into()
        })
    }

    /// From what the file holds. Nothing, if the servers are not where Antigravity keeps them.
    fn of(all: &Object, bark: Option<&str>) -> Option<Self> {
        let servers = match all.get("mcpServers") {
            None => return Some(Self::Missing),
            Some(servers) => servers.as_object()?,
        };
        let entry = servers.get("bark").map(|entry| Entry::parse(entry, bark));
        Some(match entry {
            None => Self::Missing,
            Some(Ok(entry)) => Self::Bark(entry),
            Some(Err(why)) => Self::Foreign(why),
        })
    }
}

/// A server that starts a bark: a program of that name with `mcp` for its only argument.
struct Entry {
    /// It starts the bark that shall be there. Such an entry stays as it is, with whatever it has.
    is_this: bool,
    has_full_path: bool,
    off: bool,
    /// What `agy mcp add` would not keep. Only names that this program gives, never a word from the file.
    more: Vec<&'static str>,
    /// Its keys that this program does not know, as they may be said: see `named`.
    unchecked: Vec<String>,
    /// What it starts. For looking at the file, never for saying.
    command: String,
}

impl Entry {
    /// Antigravity reads the keys of an entry in any case of their letters, and of two that differ only in that
    /// it takes the last. And where an entry has an address, it goes there and starts nothing. So only an entry
    /// with the keys as Antigravity writes them itself is taken for one that starts a bark.
    fn parse(entry: &Value, bark: Option<&str>) -> Result<Self, &'static str> {
        let entry = entry.as_object().ok_or("it is not an object")?;
        let mut unchecked = Vec::new();
        for key in entry.keys() {
            // As Antigravity compares them: `ſ` is an `s` there too.
            let plain = key.to_uppercase().to_lowercase();
            match plain.as_str() {
                "url" | "serverurl" => {
                    return Err(
                        "it has an address, which Antigravity uses in place of the command",
                    );
                }
                "command" | "args" | "env" | "disabled" if plain != *key => {
                    return Err("one of its keys is not spelled as Antigravity writes it");
                }
                "command" | "args" | "env" | "disabled" => {}
                _ => {
                    let named = setup::key(key);
                    if !unchecked.contains(&named) {
                        unchecked.push(named);
                    }
                }
            }
        }
        let command = entry.get("command").and_then(Value::as_str);
        let named = command.ok_or("it has no `command`")?;
        let command = Path::new(named);
        if !is_bark(command) {
            return Err("its `command` is another program");
        }
        if entry.get("args") != Some(&json!(["mcp"])) {
            return Err("its `args` are not `mcp` alone");
        }
        // Over a value of the wrong kind in one of these two, Antigravity leaves the entry out.
        let off = match entry.get("disabled") {
            None => false,
            Some(Value::Bool(off)) => *off,
            Some(_) => return Err("its `disabled` is not true or false"),
        };
        match entry.get("env") {
            None => {}
            Some(Value::Object(env)) if env.values().all(Value::is_string) => {}
            Some(Value::Object(_)) => return Err("a value in its `env` is not a text"),
            Some(_) => return Err("its `env` is not an object"),
        }
        let mut more = Vec::new();
        if off {
            more.push("`disabled`");
        }
        if entry.contains_key("env") {
            more.push("`env`");
        }
        if !unchecked.is_empty() {
            more.push("something that this program does not know");
        }
        Ok(Self {
            is_this: bark.is_some_and(|bark| Path::new(bark).as_os_str() == command.as_os_str()),
            has_full_path: command.is_absolute(),
            off,
            more,
            unchecked,
            command: named.into(),
        })
    }

    /// For one that is not the bark that shall be there.
    fn starts(&self) -> &'static str {
        if self.has_full_path {
            "another bark"
        } else {
            "a bark without a full path"
        }
    }
}

/// What bark keeps under its name among the hooks: one hook before a model call, which runs this program.
#[derive(PartialEq)]
struct Handler {
    program: String,
}

impl Handler {
    /// For the program that runs now. It refuses what `parse` would not take back: the next run would find
    /// something else under bark's name, and stop at what this one wrote.
    fn here(own: &Path) -> Result<Self, String> {
        let lies = shown::path(own);
        let Some(program) = own.to_str() else {
            return Err(format!(
                "this program lies in {lies}, which is not UTF-8{NOTHING}"
            ));
        };
        let here = Self {
            program: program.into(),
        };
        let why = match Self::parse(&here.render()) {
            Ok(back) if back == here => return Ok(here),
            Ok(_) => NOT_THIS,
            Err(why) => why,
        };
        Err(format!(
            "this program lies in {lies}, and bark would not know a hook for it as its own again \
            ({why}){NOTHING}"
        ))
    }

    /// What goes under `PreInvocation`. Antigravity gives the command to a shell. With `exec`, the hook takes
    /// the place of that shell, so its window is the process right above it: some shells make way for their
    /// last command by themselves and some stay, and the hook cannot tell which one started it.
    fn render(&self) -> Value {
        let command = format!("exec {} hook", quoted(&self.program));
        json!([{"type": "command", "command": command, "timeout": TIMEOUT}])
    }

    /// From what is under `PreInvocation`, wherever the program was when it was written.
    fn parse(hooks: &Value) -> Result<Self, &'static str> {
        let Some([hook]) = hooks.as_array().map(Vec::as_slice) else {
            return Err(NOT_ONE);
        };
        let is_known = |(key, value): (&String, &Value)| match key.as_str() {
            "type" => value == "command",
            "command" => true,
            "timeout" => value.is_u64(),
            _ => false,
        };
        let hook = hook.as_object().filter(|hook| hook.iter().all(is_known));
        let hook = hook.ok_or("its hook is not a command with at most a `timeout`")?;
        let command = hook.get("command").and_then(Value::as_str);
        let program = command.and_then(|command| command.strip_prefix("exec "));
        let program = program.and_then(|rest| rest.strip_suffix(" hook"));
        let program = program.and_then(unquoted);
        let program = program.filter(|program| is_named(program, "bark-agy"));
        let program = program.ok_or(NOT_THIS)?;
        if program.contains('~') {
            // It puts the home of the user there, before a shell sees the command.
            return Err(
                "the path in its command has a `~`, which Antigravity takes for the home of its user",
            );
        }
        Ok(Self { program })
    }
}

/// What is under the name `bark` among the hooks. Antigravity lets every program choose a name there.
enum Hook {
    Missing,
    Own {
        handler: Handler,
        /// In seconds, if it has one.
        timeout: Option<u64>,
        /// It is written as this program writes it now.
        as_now: bool,
        off: bool,
    },
    /// Not what bark writes, and why not.
    Foreign(&'static str),
}

impl Hook {
    fn of(all: &Object) -> Self {
        let Some(entry) = all.get("bark") else {
            return Self::Missing;
        };
        Self::parse(entry).unwrap_or_else(Self::Foreign)
    }

    fn parse(entry: &Value) -> Result<Self, &'static str> {
        let entry = entry.as_object().ok_or("it is not an object")?;
        let is_known = |key: &String| key == "enabled" || key == "PreInvocation";
        if !entry.keys().all(is_known) {
            return Err("it has more than `enabled` and `PreInvocation`");
        }
        let off = match entry.get("enabled") {
            None => false,
            Some(Value::Bool(on)) => !on,
            Some(_) => return Err("its `enabled` is not true or false"),
        };
        let hooks = entry.get("PreInvocation").ok_or(NOT_ONE)?;
        let handler = Handler::parse(hooks)?;
        Ok(Self::Own {
            timeout: hooks[0].get("timeout").and_then(Value::as_u64),
            as_now: *hooks == handler.render(),
            handler,
            off,
        })
    }
}

/// A shell reads it as one word. Antigravity gives the command of a hook to one.
pub fn quoted(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.into()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// The path that `quoted` made this of, if it did.
fn unquoted(word: &str) -> Option<String> {
    let inner = word
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''));
    let path = inner.map_or_else(|| word.into(), |inner| inner.replace(r"'\''", "'"));
    (quoted(&path) == word).then_some(path)
}

/// Whether this is a file that this user can run. A folder may be entered by the same bit, and the bits of a
/// file do not say for whom each of them is: the system does.
fn runs(program: &Path) -> bool {
    program.is_file() && rustix::fs::access(program, rustix::fs::Access::EXEC_OK).is_ok()
}

/// Whether a program with this path has this name, wherever it is.
fn is_named(path: impl AsRef<Path>, name: &str) -> bool {
    let path = path.as_ref();
    path.is_absolute() && path.file_name().is_some_and(|its| its == name)
}

/// What is the matter with a file of Antigravity.
struct Unread {
    why: String,
    /// Then nobody looked at what is in it.
    too_long: bool,
    /// What helps, where that is known.
    then: Option<&'static str>,
}

impl Unread {
    /// Before the first change.
    fn refusal(self) -> String {
        match self.then {
            Some(then) => Blocker {
                what: self.why,
                then: then.into(),
            }
            .refusal(),
            None => self.why + NOTHING,
        }
    }
}

impl From<String> for Unread {
    fn from(why: String) -> Self {
        Self {
            why,
            too_long: false,
            then: None,
        }
    }
}

impl From<Unread> for String {
    fn from(it: Unread) -> Self {
        it.why
    }
}

impl From<setup::Unread> for Unread {
    fn from(it: setup::Unread) -> Self {
        let setup::Unread { why, too_long } = it;
        let then = None;
        Self {
            why,
            too_long,
            then,
        }
    }
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

/// The text of a file of Antigravity, if it is at most so long, or `None` where there is no file.
fn read(file: &Path, most: u64) -> Result<Option<Vec<u8>>, Unread> {
    Ok(setup::read(file, most, "Antigravity")?)
}

fn is_empty(text: &[u8]) -> bool {
    text.iter().all(u8::is_ascii_whitespace)
}

/// What the file of the hooks holds. One that is not there holds nothing.
fn hooks(file: &Path, most: u64) -> Result<Object, Unread> {
    hooks_in(file, read(file, most)?.as_deref())
}

/// The same for what it was read to hold. Antigravity was never seen to write an empty one, so somebody may be in the
/// middle of saving theirs.
fn hooks_in(file: &Path, text: Option<&[u8]>) -> Result<Object, Unread> {
    match text {
        None => Ok(Object::new()),
        Some(text) if is_empty(text) => Err(Unread {
            why: format!("{} is empty", shown::path(file)),
            too_long: false,
            then: Some("write `{}` into it or delete it, and then run this again"),
        }),
        Some(text) => understood(file, text),
    }
}

fn understood(file: &Path, text: &[u8]) -> Result<Object, Unread> {
    let named = shown::path(file);
    // Only the place: what serde says about a wrong value repeats that value.
    serde_json::from_slice(text).map_err(|error| {
        let line = error.line();
        format!("{named} is not the JSON that Antigravity keeps there, at line {line}").into()
    })
}

/// Puts bark's hook into the file of the hooks, or takes it out. It judges what it loads once more: time
/// went by since the file was looked at, and `agy` ran. And whoever saves it meanwhile loses nothing. `again` is
/// what helps where the trouble names nothing.
fn rewrite(file: &Path, handler: Option<&Handler>, again: &str) -> Result<(), Blocker> {
    let place = place(file);
    let mut refused = None;
    let kept = change(&place, LONGEST, |was| {
        let all = hooks_in(file, was)?;
        let all = rewritten(all, file, handler).map_err(|blocker| {
            let what = blocker.what.clone();
            refused = Some(blocker);
            what
        })?;
        let Some((all, had)) = all else {
            return Ok(None);
        };
        let text = rendered(file, &all, Written::USUAL)?;
        let before = match (was, copy(&place)) {
            (Some(was), Some(copy)) if !had => Some(Before::of(copy, &place, was)?),
            _ => None,
        };
        Ok(Some((text, before)))
    });
    let kept = kept.map_err(|what| {
        refused.unwrap_or_else(|| Blocker {
            what,
            then: again.into(),
        })
    })?;
    if let Some(Some(before)) = kept {
        before.stays();
    }
    Ok(())
}

/// These hooks with bark's as this one, or without it, and whether bark's hook was there. `None` if they stay as
/// they are.
fn rewritten(
    mut all: Object,
    file: &Path,
    handler: Option<&Handler>,
) -> Result<Option<(Object, bool)>, Blocker> {
    let had = match Hook::of(&all) {
        Hook::Foreign(why) => return Err(not_written(file, why)),
        Hook::Own { .. } => true,
        Hook::Missing => false,
    };
    match (handler, all.get_mut("bark")) {
        (None, _) if !had => return Ok(None),
        (None, _) => {
            all.shift_remove("bark");
        }
        // Not `enabled`: somebody may have turned the hook off.
        (Some(handler), Some(Value::Object(entry))) => {
            entry.insert("PreInvocation".into(), handler.render());
        }
        (Some(handler), _) => {
            all.insert("bark".into(), json!({"PreInvocation": handler.render()}));
        }
    }
    Ok(Some((all, had)))
}

/// Whether the file of the hooks can be written so, as far as that is seen without writing: it would not be
/// longer than this program reads, and the folder that it goes into is open to this user. Antigravity has
/// added the server by the time the hook is written, so this is asked before.
fn can_rewrite(file: &Path, handler: Option<&Handler>) -> Result<(), Blocker> {
    // Read and judged a moment ago. If that has changed, it is not to be written either.
    let all = hooks(file, LONGEST).map_err(|why| Blocker {
        what: why.into(),
        then: "run this again".into(),
    })?;
    let Some((all, _)) = rewritten(all, file, handler)? else {
        return Ok(());
    };
    rendered(file, &all, Written::USUAL).map_err(|what| Blocker {
        what,
        then: "take out of it what Antigravity does not need, and then run this again".into(),
    })?;
    // Where it really is, as `rewrite` writes it.
    can_write_beside(&place(file))
}

/// Whether this user can put a file into the folder of this one. Both files are written so: under another name
/// first, beside the old one. bark does that with the hooks, and Antigravity 1.6.4 was seen to do it with the
/// servers. Where there is no folder yet, the question is about the one that it is made in. A link to nothing is
/// there: no folder can be made in its place.
fn can_write_beside(file: &Path) -> Result<(), Blocker> {
    let mut folders = file.ancestors().skip(1);
    let Some(folder) = folders.find(|folder| folder.exists() || folder.is_symlink()) else {
        return Ok(());
    };
    let named = shown::path(folder);
    let open = rustix::fs::Access::WRITE_OK | rustix::fs::Access::EXEC_OK;
    let (what, first) = if !folder.exists() {
        (
            format!("the folder {named} is a link to nothing"),
            "make the folder that it leads to, or take the link away",
        )
    } else if rustix::fs::access(folder, open).is_err() {
        (
            format!("cannot write into the folder {named}"),
            "give yourself the right to write there",
        )
    } else {
        return Ok(());
    };
    let then = format!("{first}, and then run this again");
    Err(Blocker { what, then })
}

/// Takes what is written, up to a length, and fails for more.
struct Bounded {
    text: Vec<u8>,
    most: usize,
}

impl io::Write for Bounded {
    fn write(&mut self, more: &[u8]) -> io::Result<usize> {
        if more.len() > self.most - self.text.len() {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.text.extend_from_slice(more);
        Ok(more.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Antigravity 1.6.4 was seen to write these so, as in a command with `&&` that its user allowed.
const NUMBERS: [(char, &str); 3] = [('<', "\\u003c"), ('>', "\\u003e"), ('&', "\\u0026")];

/// In JSON they can only be inside a text, so it says the same.
fn as_numbers(json: &str) -> String {
    let all = NUMBERS.into_iter();
    all.fold(json.to_owned(), |json, (letter, number)| {
        json.replace(letter, number)
    })
}

/// How a file is written, but for what is in it.
#[derive(Clone, Copy)]
struct Written<'a> {
    indent: &'a [u8],
    /// Whether the last line ends too.
    ends: bool,
    /// Whether `<`, `>` and `&` are written as numbers.
    numbers: bool,
}

impl<'a> Written<'a> {
    /// As Antigravity writes its settings, and bark the hooks.
    const USUAL: Self = Self {
        indent: b"  ",
        ends: true,
        numbers: false,
    };

    /// As far as this text shows it.
    fn of(text: &'a [u8]) -> Self {
        let second = text.split(|byte| *byte == b'\n').nth(1).unwrap_or_default();
        let is_blank = |byte: &u8| matches!(byte, b' ' | b'\t');
        let long = second.iter().take_while(|byte| is_blank(byte)).count();
        Self {
            indent: match &second[..long] {
                [] => Self::USUAL.indent,
                indent => indent,
            },
            ends: text.ends_with(b"\n"),
            numbers: {
                let text = String::from_utf8_lossy(text);
                NUMBERS.iter().any(|(_, number)| text.contains(number))
            },
        }
    }
}

/// The file as it is written: a line for each part. That is several times as long as the same on one line, and
/// with parts far inside one another many times. So it is measured here, before it is written, and no more of it
/// is made than may be written: this program would not read a longer one again.
fn rendered(file: &Path, all: &Object, form: Written) -> Result<String, String> {
    // The line ends, too.
    let most = usize::try_from(LONGEST - 1).unwrap_or(usize::MAX);
    let mut written = Bounded {
        text: Vec::new(),
        most,
    };
    // Into memory, of names and values that were read as JSON: only the length can be in the way.
    let lines = PrettyFormatter::with_indent(form.indent);
    let fits = all.serialize(&mut Serializer::with_formatter(&mut written, lines));
    let too_long = || {
        format!(
            "{} would be too long for a file of Antigravity",
            shown::path(file)
        )
    };
    fits.map_err(|_| too_long())?;
    if form.ends {
        written.text.push(b'\n');
    }
    let text = String::from_utf8(written.text).map_err(|error| error.to_string())?;
    if !form.numbers {
        return Ok(text);
    }
    let text = as_numbers(&text);
    // Here the end of the last line is in it.
    match text.len() > most + 1 {
        true => Err(too_long()),
        false => Ok(text),
    }
}

/// Where the file of the hooks really is: a link stays a link.
fn place(file: &Path) -> PathBuf {
    fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf())
}

/// Where the copy from before bark lies, beside the file. Only once, so that it stays the one from before.
fn copy(place: &Path) -> Option<PathBuf> {
    let copy = with_end(place, ".before-bark");
    (!copy.exists()).then_some(copy)
}

fn with_end(path: &Path, end: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(end);
    path.into()
}

/// Puts a file of a window there whole or not at all. All of it is written under another name first, which only this run
/// has. Two that ran at the same time with one name wrote into each other's file. Not with `put` of `bark_client`: a run
/// that was ended here may leave a token, and what deletes that knows only names of this form.
pub fn put(file: &Path, text: &[u8], mode: &Permissions) -> Result<(), String> {
    let cannot =
        |path: &Path, error: io::Error| format!("cannot write {}: {error}", shown::path(path));
    let new = with_end(file, &format!("{NEW}{}", std::process::id()));
    // One of an earlier run that had this number and did not get to its end.
    let _ = fs::remove_file(&new);
    let write = || {
        let mut options = File::options();
        // Never open to more than it shall be, also before the next line. That one is for what `umask` took away.
        options.write(true).create_new(true).mode(mode.mode());
        let mut written = options.open(&new)?;
        written.set_permissions(mode.clone())?;
        written.write_all(text)?;
        written.sync_all()
    };
    let put = write().map_err(|error| cannot(&new, error));
    let put = put.and_then(|()| fs::rename(&new, file).map_err(|error| cannot(file, error)));
    if put.is_err() {
        let _ = fs::remove_file(&new);
    }
    put
}

/// What `agy` is asked: to put this bark in, or to take bark out.
fn asked(bark: Option<&str>) -> Vec<&str> {
    match bark {
        Some(bark) => vec!["mcp", "add", "bark", "--", bark, "mcp"],
        None => vec!["mcp", "remove", "bark"],
    }
}

/// What is known when `agy` ran, or did not start.
struct Ran {
    /// How that ended, up to where a sentence may follow.
    lead: String,
    /// Whether `agy` itself says that it did what it was asked for.
    well: bool,
    /// What the file says now, whatever `agy` says: it may do its work and then fail over something else, or
    /// say nothing and not have done it.
    server: Result<Server, Unread>,
}

impl Ran {
    /// `agy` says that it did it, and the file has become too long to look.
    fn only_agy_knows(&self) -> bool {
        self.well && matches!(&self.server, Err(why) if why.too_long)
    }
}

/// Has `agy` put this bark among its servers, or take bark out, and looks what is there then. The error is that
/// there is no `agy`.
fn through_agy(servers: &Path, bark: Option<&str>) -> Result<Ran, String> {
    let args = asked(bark);
    let asked = format!("`agy {}`", shown::command(&args));
    let ran = antigravity()?.args(&args).stdin(Stdio::null()).output();
    let (lead, well) = match ran {
        Err(error) => (format!("`agy` does not start: {error}{NOTHING}. "), false),
        Ok(ran) if ran.status.success() => (format!("{asked} reported no error. "), true),
        // Antigravity repeats what its files say, so it is led in and moved in.
        Ok(ran) => match shown::moved_in(&String::from_utf8_lossy(&ran.stderr)) {
            said if said.is_empty() => (format!("{asked} failed and said nothing. "), false),
            said => (format!("{asked} failed. Antigravity said:{said}\n"), false),
        },
    };
    let server = Server::read(servers, bark, LONGEST);
    Ok(Ran { lead, well, server })
}

/// The `agy` that is started, with its full path.
fn found() -> Option<PathBuf> {
    on_path("agy", std::env::var_os("PATH").as_deref())
}

pub fn program() -> Result<PathBuf, String> {
    found().ok_or_else(|| "`agy` is not on the PATH. Is Antigravity installed?".into())
}

/// `agy` as this program starts it: from a folder that is no project, and without an update of Antigravity on the
/// way. A question changes nothing, and a change nothing but what it says.
fn antigravity() -> Result<Command, String> {
    let mut agy = Command::new(program()?);
    agy.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1").current_dir("/");
    Ok(agy)
}
