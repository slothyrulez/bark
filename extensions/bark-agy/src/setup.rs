//! Puts bark into Antigravity, and takes it out again: one server, which `agy mcp` keeps, and one hook in a
//! file of Antigravity. Both files belong to somebody else, so whatever is odd stops it, and nothing that they
//! hold is said again.
//!
//! What reads a file here says only what is the matter with it. What follows from that depends on how far the
//! work came, and only `Plan::carry_out` and `remove` know that.

use std::fmt;
use std::fs::{self, File, Permissions};
use std::io::{self, Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use bark_client::{
    ASK_SLACK, NOT_INSTALLED, NOTHING_TO_DO, STATE_PATIENCE, Unanswered, ask, is_version, on_path,
    shown,
};
use serde_json::{Map, Value, json};

/// In seconds. The hook gives up long before.
const TIMEOUT: u64 = 5;

/// What an error ends with when it came before the first change.
const NOTHING: &str = ", so nothing changed";

/// How long `agy` may take to say its version, for `state`, and how much is kept of what it says. Nothing else
/// there waits. bark does not wait longer than `STATE_PATIENCE` for all of `state`, so a change of this that goes
/// over it does not build.
const AGENT: Duration = Duration::from_secs(3);
const _: () = assert!((AGENT.as_millis() + ASK_SLACK.as_millis()) < STATE_PATIENCE.as_millis());
const MOST: usize = 16 * 1024;
/// The longest file of Antigravity that `setup` reads, and that it writes: far more than Antigravity keeps there.
/// bark writes the hooks with a line for each part, which makes a file several times as long as it may have been.
const LONGEST: u64 = 64 * 1024 * 1024;
/// And the longest that `state` reads. bark waits for that one, and how long it takes to understand a file goes by
/// the number of values in it: 64 MiB of small ones take longer than bark waits.
const STATE_READS: u64 = 8 * 1024 * 1024;

/// What `agent: ` says when there is no Antigravity. Then nothing more is said.
const NOT_FOUND: &str = "not found";

const NOT_ONE: &str = "its `PreInvocation` is not a list of one hook";
const NOT_THIS: &str = "its command is not `exec`, the full path of a `bark-agy`, and `hook`";

type Object = Map<String, Value>;

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    Write,
    Remove,
}

/// What it says when it is done and how it ends then, or why it is not done.
pub fn setup(change: Change, bark: Option<&Path>) -> Result<(String, u8), String> {
    let files = Files::locate();
    let named = files.and_then(|files| Ok((files, bark.map(checked).transpose()?)));
    if change == Change::Remove {
        // What is taken out is known without a bark, and without the place of this program.
        return Ok((remove(&named?.0)?, 0));
    }
    let planned = named.and_then(|(files, named)| {
        let own = std::env::current_exe()
            .map_err(|error| format!("this program does not find itself: {error}{NOTHING}"))?;
        let bark = match named {
            Some(bark) => bark,
            None => beside(&own)?,
        };
        let handler = Handler::here(&own)?;
        let plan = Plan::of(&files, &bark, &handler).map_err(|why| format!("{why}{NOTHING}"))?;
        Ok(match change {
            Change::Write => plan.carry_out().map(|said| (said, 0)),
            // Antigravity itself adds the server, so that needs an `agy`. Only when it shows: asked to change
            // something, it fails over this as over anything else.
            _ if plan.needs_agy() && found().is_none() => Ok(not_installed()),
            _ => plan.shown(),
        })
    });
    match planned {
        // Where it cannot tell what is to do and there is no Antigravity, that is the first thing to say.
        Err(_) if change == Change::Show && found().is_none() => Ok(not_installed()),
        planned => planned?,
    }
}

/// Not "is not installed": somebody may reach theirs in another way.
fn not_installed() -> (String, u8) {
    let none = "bark finds no Antigravity: `agy` is not on the PATH.\n";
    (none.into(), NOT_INSTALLED)
}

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
    let is_bark = |command: &Path| {
        bark.as_deref()
            .is_some_and(|bark| is_same(command, Path::new(bark)))
    };
    let too_long = "not looked at, the file is too long";
    let server = match Server::read(&files.servers, bark.as_deref(), STATE_READS) {
        Err(why) if why.too_long => too_long,
        Err(_) => "not understood",
        Ok(Server::Missing) => "missing",
        Ok(Server::Foreign(_)) => "another server has the name",
        // A bark has more than one name where a link leads to it, and names itself by any of them. Where it is
        // gone, the texts decide.
        Ok(Server::Bark(entry)) => match (entry.is_this || is_bark(&entry.command), entry.off) {
            (true, false) => "starts this bark",
            (true, true) => "starts this bark, turned off",
            (false, _) => "starts another bark than this one",
        },
    };
    let hook = match read(&files.hooks, STATE_READS).map(|all| Hook::of(&all)) {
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
            let is_here = |own: &PathBuf| is_same(Path::new(&handler.program), own);
            let not = match as_now && own.as_ref().is_some_and(is_here) {
                true => "",
                false => "not ",
            };
            let off = if off { ", turned off" } else { "" };
            format!("{not}as `bark setup agy` makes it{off}")
        }
    };
    format!("agent: {agent}\nServer: {server}\nHook: {hook}\n")
}

/// The version that `agy --version` prints, `1.6.4` and nothing else, or why there is none. Only a line that is a
/// version as a whole counts: a number somewhere in what Antigravity prints may be anything, and so may the start
/// of a line that was cut.
fn agent() -> String {
    let Ok(mut agy) = antigravity() else {
        return NOT_FOUND.into();
    };
    let said = match ask(agy.arg("--version"), AGENT, MOST) {
        Ok(answer) => answer,
        // It was found, so what is missing is the program that it is written for.
        Err(Unanswered::Missing | Unanswered::Unstarted) => return "does not start".into(),
        Err(Unanswered::Silent) => return "does not answer".into(),
    };
    let version = said.lines().find(|line| is_version(line));
    version.map_or_else(|| "says nothing".into(), str::to_owned)
}

fn remove(files: &Files) -> Result<String, String> {
    let nothing = |why| format!("{why}{NOTHING}");
    // Both are read before anything changes.
    let server = match Server::read(&files.servers, None, LONGEST) {
        // `agy` itself may have made it so long when it added bark. The hook goes all the same.
        Err(why) if why.too_long => Err(format!(
            "{why}, so a server of bark may still be in it: `agy {}` takes it out",
            shown::command(&asked(None))
        )),
        server => Ok(server.map_err(nothing)?),
    };
    let hook = Hook::of(&read(&files.hooks, LONGEST).map_err(nothing)?);
    // Only what is bark's goes. What somebody else has under its name stays, and it is said.
    let mut stays = String::new();
    // What a bark has more than bark writes.
    let more = match &server {
        Ok(Server::Bark(entry)) => Some(&entry.more),
        Ok(Server::Missing) | Err(_) => None,
        Ok(Server::Foreign(why)) => {
            stays.push_str(&not_barks(&files.servers, why).stays());
            None
        }
    };
    let has_hook = match hook {
        Hook::Own { .. } => true,
        Hook::Missing => false,
        Hook::Foreign(why) => {
            stays.push_str(&not_written(&files.hooks, why).stays());
            false
        }
    };
    // Both are looked at before the first of them changes.
    if more.is_some() {
        can_write_beside(&files.servers).map_err(|blocker| blocker.refusal())?;
    }
    if has_hook {
        can_rewrite(&files.hooks, None).map_err(|blocker| blocker.refusal())?;
    }
    if more.is_some() {
        through_agy(&files.servers, None).map_err(|why| match why.too_long {
            true if has_hook => format!(
                "{why}. The server is out, the hook is not: run `bark setup agy --remove` again"
            ),
            true => format!("{why}. The server is out"),
            false => why.into(),
        })?;
    }
    if has_hook {
        let after = match more {
            Some(_) => ". The server is out, the hook is not: run `bark setup agy --remove` again",
            None => NOTHING,
        };
        rewrite(&files.hooks, None).map_err(|why| format!("{why}{after}"))?;
    }
    if let Err(why) = &server {
        let hook = if has_hook {
            "The hook is out"
        } else {
            "Nothing changed"
        };
        return Err(format!("{why}. {hook}"));
    }
    if more.is_none() && !has_hook {
        return Ok(format!("bark is not in Antigravity.\n{stays}"));
    }
    // Seen in an open window of Antigravity 1.6.4: the hook was gone at its next prompt, the server stayed.
    let mut said =
        "bark is no longer in Antigravity. A window that is open now keeps bark's tools until it \
        ends, and is no longer told of mail.\n"
            .to_owned();
    // Somebody set that, and it went with the entry.
    if let Some(more) = more.filter(|more| !more.is_empty()) {
        said.push_str(&format!(
            "The server had {}, which bark does not write.\n",
            more.join(" and ")
        ));
    }
    Ok(said + &stays)
}

/// The two files of Antigravity that bark is in.
struct Files {
    servers: PathBuf,
    hooks: PathBuf,
}

impl Files {
    /// Where Antigravity keeps what its user set. It finds the place through `HOME` alone.
    fn locate() -> Result<Self, String> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let home = home.filter(|home| home.is_absolute());
        let home = home.ok_or_else(|| format!("HOME is not a full path{NOTHING}"))?;
        let folder = home.join(".gemini/config");
        Ok(Self {
            servers: folder.join("mcp_config.json"),
            hooks: folder.join("hooks.json"),
        })
    }
}

/// The bark that somebody named. Antigravity starts it from a folder of its own, so only a full path finds it.
fn checked(bark: &Path) -> Result<String, String> {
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
    if !is_named(bark, "bark") {
        // It would not know its own entry again.
        return Err(odd("does not have the name `bark`"));
    }
    if !runs(bark) {
        return Err(odd("cannot be run"));
    }
    let bark = bark.to_str().ok_or_else(|| odd("is not UTF-8"))?;
    Ok(bark.into())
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
            "run `agy {}` yourself if the link may go, or {by_hand} the file behind the link by hand, and then \
            run this again",
            shown::command(&asked(bark))
        ),
    })
}

/// What is to do, from one look at both files. Without an option it is shown, and `--write` carries it out, so
/// the two cannot say different things.
struct Plan<'a> {
    files: &'a Files,
    bark: &'a str,
    handler: &'a Handler,
    server: ServerStep,
    hook: HookStep,
}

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
    /// The error is what it could not read.
    fn of(hooks: &Path, handler: &Handler) -> Result<Self, NotRead> {
        Ok(match Hook::of(&read(hooks, LONGEST)?) {
            Hook::Foreign(why) => Self::Blocked(not_written(hooks, why)),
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
    fn of(files: &'a Files, bark: &'a str, handler: &'a Handler) -> Result<Self, NotRead> {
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
        matches!(
            (&self.server, &self.hook),
            (ServerStep::Keep { .. }, HookStep::Keep { .. })
        )
    }

    /// What somebody turned off stays off, and is said.
    fn notes(&self) -> String {
        let mut notes = String::new();
        if let ServerStep::Keep { off: true, .. } = self.server {
            notes.push_str("Its server is turned off there: `agy mcp enable bark` turns it on.\n");
        }
        if let HookStep::Keep { off: true } | HookStep::Write { off: true, .. } = self.hook {
            notes.push_str(&format!(
                "Its hook is turned off there: `enabled` is false for it in {}.\n",
                shown::path(&self.files.hooks)
            ));
        }
        notes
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
            None => format!("bark is already in Antigravity.\n{notes}"),
        }
    }

    /// What `--write` would do, and how `setup` ends with that. What `--write` would refuse is refused here too:
    /// nobody shall say yes to a plan that then fails.
    fn shown(&self) -> Result<(String, u8), String> {
        self.can_be_done()?;
        if self.is_done() {
            return Ok((self.already(), NOTHING_TO_DO));
        }
        let notes = self.notes();
        let (servers, hooks) = (
            shown::path(&self.files.servers),
            shown::path(&self.files.hooks),
        );
        let add = shown::command(&asked(Some(self.bark)));
        let adds = format!("The server:\n\nagy {add}\n\nAntigravity keeps it in {servers}.\n");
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
        let plan = format!(
            "bark needs a server and a hook in Antigravity. Nothing has changed yet.\n\n\
            {server}\n{hook}\n\
            `bark setup agy --write` adds what is missing, and `bark setup agy --remove` takes it out again.\n{notes}"
        );
        Ok((plan, 0))
    }

    /// The server first: a hook without it would tell about mail that no tool can read.
    fn carry_out(mut self) -> Result<String, String> {
        self.can_be_done()?;
        if self.is_done() {
            return Ok(self.already());
        }
        let adds = matches!(self.server, ServerStep::Add | ServerStep::Replace(_));
        let after = if adds {
            ". The server is in, the hook is not: run `bark setup agy --write` again"
        } else {
            NOTHING
        };
        if adds {
            let hooks = matches!(self.hook, HookStep::Write { .. });
            through_agy(&self.files.servers, Some(self.bark)).map_err(|why| {
                if !why.too_long {
                    return why.into();
                }
                let hook = if hooks { ", the hook is not" } else { "" };
                format!(
                    "{why}. The server is in{hook}: `agy mcp remove bark` takes {} out again",
                    if hooks { "the server" } else { "it" }
                )
            })?;
            // Also when it was to stay: it is told as it is now, not as it was before `agy` ran.
            let hook = HookStep::of(&self.files.hooks, self.handler);
            self.hook = hook.map_err(|why| format!("{why}{after}"))?;
            if let HookStep::Blocked(blocker) = &self.hook {
                return Err(format!("{}{after}", blocker.what));
            }
        }
        if let HookStep::Write { .. } = self.hook {
            rewrite(&self.files.hooks, Some(self.handler))
                .map_err(|why| format!("{why}{after}"))?;
        }
        // Somebody may have set what went on purpose, such as the time limit of the hook.
        let mut replaced = String::new();
        if let ServerStep::Replace(started) = self.server {
            replaced.push_str(&format!(
                "It replaced the server `bark` that was there, which started {started}.\n"
            ));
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
            window is told at each prompt how much mail is unread.\n\
            bark cannot wake an Antigravity window yet.\n{replaced}{notes}"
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
    fn read(file: &Path, bark: Option<&str>, most: u64) -> Result<Self, NotRead> {
        let server = Self::of(&read(file, most)?, bark);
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
    command: PathBuf,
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
                    let named = named(key);
                    if !unchecked.contains(&named) {
                        unchecked.push(named);
                    }
                }
            }
        }
        let command = entry.get("command").and_then(Value::as_str);
        let command = Path::new(command.ok_or("it has no `command`")?);
        if command.file_name().is_none_or(|name| name != "bark") {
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
            command: command.into(),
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
fn quoted(word: &str) -> String {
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

/// A key of bark's own entry, as it may be said. Somebody else wrote it, so only a plain word is repeated.
fn named(key: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if !key.is_empty() && key.len() <= 40 && key.chars().all(plain) {
        format!("`{key}`")
    } else {
        "a key that is no plain word".into()
    }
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

/// Whether the two are names of one file: the same path, a link to it, or a second name for it. Only full paths
/// say that: another one would be looked for from the folder of this program, and Antigravity starts it from its
/// own. Where one of them cannot be looked at, they are not known to be the same.
fn is_same(one: &Path, other: &Path) -> bool {
    let file = |path: &Path| {
        let file = fs::metadata(path).ok().filter(|_| path.is_absolute())?;
        Some((file.dev(), file.ino()))
    };
    file(one).is_some_and(|one| Some(one) == file(other))
}

/// What is the matter with a file of Antigravity.
struct NotRead {
    why: String,
    /// Then nobody looked at what is in it.
    too_long: bool,
}

impl From<String> for NotRead {
    fn from(why: String) -> Self {
        let too_long = false;
        Self { why, too_long }
    }
}

impl From<NotRead> for String {
    fn from(it: NotRead) -> Self {
        it.why
    }
}

impl fmt::Display for NotRead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.why)
    }
}

/// What a file of Antigravity holds. One that is not there holds nothing, and neither does an empty one:
/// Antigravity takes it so.
///
/// Only a file, and at most so many bytes of it: a pipe under that name would never end, and neither would a
/// link to one. Nothing here may wait, least of all for a report.
fn read(file: &Path, most: u64) -> Result<Object, NotRead> {
    let named = shown::path(file);
    if fs::metadata(file).is_ok_and(|it| !it.is_file()) {
        return Err(format!("{named} is not a file").into());
    }
    let text = File::open(file).and_then(|file| {
        let mut text = Vec::new();
        file.take(most + 1).read_to_end(&mut text)?;
        Ok(text)
    });
    let text = match text {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !file.is_symlink() => {
            return Ok(Object::new());
        }
        text => text.map_err(|error| format!("{named} cannot be read: {error}"))?,
    };
    if u64::try_from(text.len()).is_ok_and(|it| it > most) {
        return Err(NotRead {
            why: format!("{named} is too long for a file of Antigravity"),
            too_long: true,
        });
    }
    if text.iter().all(u8::is_ascii_whitespace) {
        return Ok(Object::new());
    }
    // Only the place: what serde says about a wrong value repeats that value.
    serde_json::from_slice(&text).map_err(|error| {
        let line = error.line();
        format!("{named} is not the JSON that Antigravity keeps there, at line {line}").into()
    })
}

/// Puts bark's hook into the file of the hooks, or takes it out. It judges what it loads once more: time
/// went by since the file was looked at, and `agy` ran. The error is what is the matter.
fn rewrite(file: &Path, handler: Option<&Handler>) -> Result<(), String> {
    match rewritten(file, handler)? {
        Some((all, had)) => store(file, &all, !had),
        None => Ok(()),
    }
}

/// What the file of the hooks holds with bark's hook as this one, or without it, and whether bark's hook was
/// there. `None` if the file stays as it is.
fn rewritten(file: &Path, handler: Option<&Handler>) -> Result<Option<(Object, bool)>, String> {
    let mut all = read(file, LONGEST)?;
    let had = match Hook::of(&all) {
        Hook::Foreign(why) => return Err(not_written(file, why).what),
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
    let again = |what| Blocker {
        what,
        then: "run this again".into(),
    };
    let Some((all, _)) = rewritten(file, handler).map_err(again)? else {
        return Ok(());
    };
    rendered(file, &all).map_err(|what| Blocker {
        what,
        then: "take out of it what Antigravity does not need, and then run this again".into(),
    })?;
    // Where it really is, as `store` writes it.
    can_write_beside(&fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf()))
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

/// The file as it is written: a line for each part. That is several times as long as the same on one line, and
/// with parts far inside one another many times. So it is measured here, before it is written, and no more of it
/// is made than may be written: this program would not read a longer one again.
fn rendered(file: &Path, all: &Object) -> Result<Vec<u8>, String> {
    // The line ends, too.
    let most = usize::try_from(LONGEST - 1).unwrap_or(usize::MAX);
    let mut written = Bounded {
        text: Vec::new(),
        most,
    };
    // Into memory, of names and values that were read as JSON: only the length can be in the way.
    let fits = serde_json::to_writer_pretty(&mut written, all);
    fits.map_err(|_| {
        format!(
            "{} would be too long for a file of Antigravity",
            shown::path(file)
        )
    })?;
    written.text.push(b'\n');
    Ok(written.text)
}

/// Writes the file of the hooks, in the place where it really is: a link stays a link. With `copies`, what was
/// there is kept beside it, once.
fn store(file: &Path, all: &Object, copies: bool) -> Result<(), String> {
    let cannot =
        |path: &Path, error: io::Error| format!("cannot write {}: {error}", shown::path(path));
    let text = rendered(file, all)?;
    let (target, mode) = match fs::canonicalize(file) {
        Ok(target) => {
            let mode = fs::metadata(&target).map_err(|error| cannot(&target, error))?;
            (target, mode.permissions())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(folder) = file.parent() {
                fs::create_dir_all(folder).map_err(|error| cannot(folder, error))?;
            }
            (file.to_path_buf(), Permissions::from_mode(0o600))
        }
        Err(error) => return Err(cannot(file, error)),
    };
    // Only once, so that it stays the one from before bark.
    let copy = with_end(&target, ".before-bark");
    if copies && target.exists() && !copy.exists() {
        let before = fs::read(&target).map_err(|error| cannot(&copy, error))?;
        put(&copy, &before, &mode)?;
    }
    put(&target, &text, &mode)
}

fn with_end(path: &Path, end: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(end);
    path.into()
}

/// Puts a file there whole or not at all: a window reads the hooks at any time, and a copy that is there is kept
/// for good. So all of it is written under another name first, which only this run has. Two that ran at the
/// same time with one name wrote into each other's file.
fn put(file: &Path, text: &[u8], mode: &Permissions) -> Result<(), String> {
    let cannot =
        |path: &Path, error: io::Error| format!("cannot write {}: {error}", shown::path(path));
    let new = with_end(file, &format!(".bark-new.{}", std::process::id()));
    // One of an earlier run that had this number and did not get to its end.
    let _ = fs::remove_file(&new);
    let write = || {
        let mut written = File::options().write(true).create_new(true).open(&new)?;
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

/// Has `agy` put this bark among its servers, or take bark out, and looks whether it did. Nothing changed when
/// it stops at a link. After that `agy` ran, and the error says so.
fn through_agy(servers: &Path, bark: Option<&str>) -> Result<(), NotRead> {
    if let Some(link) = linked(servers, bark) {
        return Err(link.refusal().into());
    }
    let args = asked(bark);
    agy(&args)?;
    let though = format!("though `agy {}` did not fail", shown::command(&args));
    let server = Server::read(servers, bark, LONGEST).map_err(|it| NotRead {
        why: format!("{it}, {though}"),
        ..it
    })?;
    match (bark, server) {
        (None, Server::Missing) => Ok(()),
        (Some(_), Server::Bark(entry)) if entry.is_this && !entry.off => Ok(()),
        (None, _) => Err(format!("bark is still in Antigravity, {though}").into()),
        (Some(_), _) => Err(format!("bark is still not in Antigravity, {though}").into()),
    }
}

/// The `agy` that is started, with its full path.
fn found() -> Option<PathBuf> {
    on_path("agy", std::env::var_os("PATH").as_deref())
}

fn program() -> Result<PathBuf, String> {
    found().ok_or_else(|| "`agy` is not on the PATH. Is Antigravity installed?".into())
}

/// `agy` as this program starts it: from a folder that is no project, and without an update of Antigravity on the
/// way. A question changes nothing, and a change nothing but what it says.
fn antigravity() -> Result<Command, String> {
    let mut agy = Command::new(program()?);
    agy.env("AGY_CLI_DISABLE_AUTO_UPDATE", "1").current_dir("/");
    Ok(agy)
}

/// Runs `agy`, and says why if that fails.
fn agy(args: &[&str]) -> Result<(), String> {
    let ran = antigravity()?.args(args).stdin(Stdio::null()).output();
    let ran = ran.map_err(|error| format!("`agy` does not start: {error}"))?;
    if ran.status.success() {
        return Ok(());
    }
    // Antigravity repeats what its files say, so it is led in and moved in.
    let said = match shown::moved_in(&String::from_utf8_lossy(&ran.stderr)) {
        said if said.is_empty() => " and said nothing".into(),
        said => format!(". Antigravity said:{said}"),
    };
    Err(format!("`agy {}` failed{said}", shown::command(args)))
}
