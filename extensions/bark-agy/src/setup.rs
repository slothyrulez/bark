//! Puts bark into Antigravity, and takes it out again: one server, which `agy mcp` keeps, and one hook in a
//! file of Antigravity. Both files belong to somebody else, so whatever is odd stops it, and nothing that they
//! hold is said again.
//!
//! What reads a file here says only what is the matter with it. What follows from that depends on how far the
//! work came, and only `Plan::carry_out` and `remove` know that.

use std::fs::{self, File, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value, json};

/// In seconds. The hook gives up long before.
const TIMEOUT: u64 = 5;

/// What an error ends with when it came before the first change.
const NOTHING: &str = ", so nothing changed";

const NOT_ONE: &str = "its `PreInvocation` is not a list of one hook";
const NOT_THIS: &str = "its command is not `hook` of a `bark-agy` with a full path";

type Object = Map<String, Value>;

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    Write,
    Remove,
}

/// What it says when it is done, or why it is not.
pub fn setup(change: Change, bark: Option<&Path>) -> Result<String, String> {
    let files = Files::locate()?;
    let named = bark.map(checked).transpose()?;
    if change == Change::Remove {
        // What is taken out is known without a bark, and without the place of this program.
        return remove(&files);
    }
    let own = std::env::current_exe()
        .map_err(|error| format!("this program does not find itself: {error}{NOTHING}"))?;
    let bark = match named {
        Some(bark) => bark,
        None => beside(&own)?,
    };
    let handler = Handler::here(&own)?;
    let plan = Plan::of(&files, &bark, &handler).map_err(|why| format!("{why}{NOTHING}"))?;
    match change {
        Change::Write => plan.carry_out(),
        _ => Ok(plan.shown()),
    }
}

fn remove(files: &Files) -> Result<String, String> {
    let nothing = |why| format!("{why}{NOTHING}");
    // Both are read before anything changes.
    let server = Server::read(&files.servers, None).map_err(nothing)?;
    let hook = Hook::of(&read(&files.hooks).map_err(nothing)?);
    let more = match &server {
        Server::Foreign(why) => {
            return Err(not_barks(&files.servers, why, Change::Remove).refusal());
        }
        Server::Bark(entry) => Some(&entry.more),
        Server::Missing => None,
    };
    let has_hook = match hook {
        Hook::Foreign(why) => return Err(not_written(&files.hooks, why).refusal()),
        Hook::Own { .. } => true,
        Hook::Missing => false,
    };
    if more.is_none() && !has_hook {
        return Ok("bark is not in Antigravity.\n".into());
    }
    if more.is_some() {
        through_agy(&files.servers, None)?;
    }
    if has_hook {
        let after = match more {
            Some(_) => ". The server is out, the hook is not: run `setup --remove` again",
            None => NOTHING,
        };
        rewrite(&files.hooks, None).map_err(|why| format!("{why}{after}"))?;
    }
    let mut said =
        "bark is no longer in Antigravity. Windows that are open now keep it until they end.\n"
            .to_owned();
    // Somebody set that, and it went with the entry.
    if let Some(more) = more.filter(|more| !more.is_empty()) {
        said.push_str(&format!(
            "The server had {}, which bark does not write.\n",
            more.join(" and ")
        ));
    }
    Ok(said)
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
    let odd = |why: &str| format!("`--bark` {why}{NOTHING}: {}", bark.display());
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
            bark.display()
        ));
    }
    let bark = bark.into_os_string().into_string();
    bark.map_err(|_| format!("the path of bark is not UTF-8{NOTHING}"))
}

/// Something that stops a change, and that somebody has to see to. Without an option it is only shown.
struct Blocker {
    what: String,
    /// What somebody does about it.
    then: String,
}

impl Blocker {
    fn shown(&self) -> String {
        let mut letters = self.what.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        let what: String = first.into_iter().chain(letters).collect();
        format!("{what}: {}.\n", self.then)
    }

    fn refusal(&self) -> String {
        format!("{}{NOTHING}: {}", self.what, self.then)
    }
}

/// About a server `bark` that starts no bark.
fn not_barks(servers: &Path, why: &str, change: Change) -> Blocker {
    let then = match change {
        Change::Remove => "bark takes out only a bark, so take this one out by hand if it shall go",
        _ => "give it another name there or take it out by hand, and then run this again",
    };
    Blocker {
        what: format!(
            "the server `bark` in {} is not bark's ({why})",
            servers.display()
        ),
        then: then.into(),
    }
}

/// About something else under bark's name among the hooks. bark has no way out of that itself, so this names
/// the file and the key.
fn not_written(hooks: &Path, why: &str) -> Blocker {
    let then = "take that key out of the file by hand, or give it another name there, and then run this again";
    Blocker {
        what: format!(
            "the key `bark` in {} holds something that bark did not write ({why})",
            hooks.display()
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
            servers.display()
        ),
        then: format!(
            "run `agy {}` yourself if the link may go, or {by_hand} the file behind the link by hand, and then \
            run this again",
            shown(&asked(bark))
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
    },
    Add,
    /// With what the entry starts that is there now.
    Replace(&'static str),
    Blocked(Blocker),
}

enum HookStep {
    Keep { off: bool },
    Write { replaces: bool, off: bool },
    Blocked(Blocker),
}

impl<'a> Plan<'a> {
    /// The error is what it could not read.
    fn of(files: &'a Files, bark: &'a str, handler: &'a Handler) -> Result<Self, String> {
        let servers = &files.servers;
        let server = match Server::read(servers, Some(bark))? {
            Server::Foreign(why) => ServerStep::Blocked(not_barks(servers, why, Change::Write)),
            Server::Bark(entry) if entry.is_this => match entry.elsewhere {
                None => ServerStep::Keep { off: entry.off },
                // Its tools may come from there, and then "bark is in Antigravity" would not be true.
                Some(key) => ServerStep::Blocked(Blocker {
                    what: format!(
                        "the server `bark` in {} has a {key} beside its command, and bark cannot tell which of \
                        the two Antigravity uses",
                        servers.display()
                    ),
                    then: format!(
                        "take the {key} out of it there by hand, or have `setup --remove` take the entry out"
                    ),
                }),
            },
            Server::Bark(entry) if !entry.more.is_empty() => ServerStep::Blocked(Blocker {
                what: format!(
                    "the server `bark` in {} starts {} and has {}, which `agy mcp add` would not keep",
                    servers.display(),
                    entry.starts(),
                    entry.more.join(" and ")
                ),
                then: "`setup --remove` takes it out".into(),
            }),
            server => match (linked(servers, Some(bark)), server) {
                (Some(link), _) => ServerStep::Blocked(link),
                (None, Server::Bark(entry)) => ServerStep::Replace(entry.starts()),
                (None, _) => ServerStep::Add,
            },
        };
        let hook = match Hook::of(&read(&files.hooks)?) {
            Hook::Foreign(why) => HookStep::Blocked(not_written(&files.hooks, why)),
            Hook::Missing => HookStep::Write {
                replaces: false,
                off: false,
            },
            Hook::Own {
                handler: its,
                as_now: true,
                off,
            } if its == *handler => HookStep::Keep { off },
            Hook::Own { off, .. } => HookStep::Write {
                replaces: true,
                off,
            },
        };
        Ok(Self {
            files,
            bark,
            handler,
            server,
            hook,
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

    fn is_done(&self) -> bool {
        matches!(
            (&self.server, &self.hook),
            (ServerStep::Keep { .. }, HookStep::Keep { .. })
        )
    }

    /// What somebody turned off stays off, and is said.
    fn notes(&self) -> String {
        let mut notes = String::new();
        if let ServerStep::Keep { off: true } = self.server {
            notes.push_str("Its server is turned off there: `agy mcp enable bark` turns it on.\n");
        }
        if let HookStep::Keep { off: true } | HookStep::Write { off: true, .. } = self.hook {
            notes.push_str(&format!(
                "Its hook is turned off there: `enabled` is false for it in {}.\n",
                self.files.hooks.display()
            ));
        }
        notes
    }

    fn shown(&self) -> String {
        let blockers: String = self.blockers().map(Blocker::shown).collect();
        if !blockers.is_empty() {
            return blockers;
        }
        let notes = self.notes();
        if self.is_done() {
            return format!("bark is already in Antigravity.\n{notes}");
        }
        let (servers, hooks) = (self.files.servers.display(), self.files.hooks.display());
        let add = shown(&asked(Some(self.bark)));
        let adds = format!("The server:\n\nagy {add}\n\nAntigravity keeps it in {servers}.\n");
        let server = match &self.server {
            ServerStep::Add => adds,
            ServerStep::Replace(starts) => format!(
                "{adds}It would replace the server `bark` that is there now, which starts {starts}.\n"
            ),
            _ => format!("The server is there already, in {servers}.\n"),
        };
        let hook = match self.hook {
            HookStep::Write { replaces, .. } => {
                let entry = json!({"bark": {"PreInvocation": self.handler.render()}});
                let replaces = if replaces {
                    "\nIt would replace the hook of bark that is there now.\n"
                } else {
                    ""
                };
                format!("The hook, in {hooks}:\n\n{entry:#}\n{replaces}")
            }
            _ => format!("The hook is there already, in {hooks}.\n"),
        };
        format!(
            "bark needs a server and a hook in Antigravity. Nothing has changed yet.\n\n\
            {server}\n{hook}\n\
            `setup --write` adds what is missing, and `setup --remove` takes it out again.\n{notes}"
        )
    }

    /// The server first: a hook without it would tell about mail that no tool can read.
    fn carry_out(&self) -> Result<String, String> {
        if let Some(blocker) = self.blockers().next() {
            return Err(blocker.refusal());
        }
        let notes = self.notes();
        if self.is_done() {
            return Ok(format!("bark is already in Antigravity.\n{notes}"));
        }
        let adds = matches!(self.server, ServerStep::Add | ServerStep::Replace(_));
        if adds {
            through_agy(&self.files.servers, Some(self.bark))?;
        }
        if let HookStep::Write { .. } = self.hook {
            let after = if adds {
                ". The server is in, the hook is not: run `setup --write` again"
            } else {
                NOTHING
            };
            rewrite(&self.files.hooks, Some(self.handler))
                .map_err(|why| format!("{why}{after}"))?;
        }
        Ok(format!(
            "bark is in Antigravity now. New windows have its tools, and windows that were open before must be \
            started again.\n\
            Antigravity asks before the first call of each tool whether it may call it. After its first call, a \
            window is told at each prompt how much mail is unread.\n\
            bark cannot wake an Antigravity window yet.\n{notes}"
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
    fn read(file: &Path, bark: Option<&str>) -> Result<Self, String> {
        let all = read(file)?;
        let servers = match all.get("mcpServers") {
            None => return Ok(Self::Missing),
            Some(Value::Object(servers)) => servers,
            Some(_) => {
                return Err(format!(
                    "{} has an `mcpServers` that is not an object",
                    file.display()
                ));
            }
        };
        let entry = servers.get("bark").map(|entry| Entry::parse(entry, bark));
        Ok(match entry {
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
    /// The key of an address that it has beside its command. Which of the two Antigravity uses is not known.
    elsewhere: Option<&'static str>,
    off: bool,
    /// What `agy mcp add` would not keep. Only names that this program gives, never a word from the file.
    more: Vec<&'static str>,
}

impl Entry {
    fn parse(entry: &Value, bark: Option<&str>) -> Result<Self, &'static str> {
        let entry = entry.as_object().ok_or("it is not an object")?;
        let command = entry.get("command").and_then(Value::as_str);
        let command = Path::new(command.ok_or("it has no `command`")?);
        if command.file_name().is_none_or(|name| name != "bark") {
            return Err("its `command` is another program");
        }
        if entry.get("args") != Some(&json!(["mcp"])) {
            return Err("its `args` are not `mcp` alone");
        }
        let off = entry.get("disabled") == Some(&Value::Bool(true));
        let mut more = Vec::new();
        if off {
            more.push("`disabled`");
        }
        if entry.contains_key("env") {
            more.push("`env`");
        }
        let elsewhere = ["url", "serverUrl"].map(|key| entry.contains_key(key));
        let elsewhere = ["`url`", "`serverUrl`"].into_iter().zip(elsewhere);
        let elsewhere: Vec<_> = elsewhere
            .filter_map(|(name, has)| has.then_some(name))
            .collect();
        more.extend(&elsewhere);
        let is_known = |(key, value): (&String, &Value)| match key.as_str() {
            "command" | "args" | "env" | "url" | "serverUrl" => true,
            "disabled" => value.is_boolean(),
            _ => false,
        };
        if !entry.iter().all(is_known) {
            more.push("something that this program does not know");
        }
        Ok(Self {
            is_this: bark.is_some_and(|bark| Path::new(bark).as_os_str() == command.as_os_str()),
            has_full_path: command.is_absolute(),
            elsewhere: elsewhere.first().copied(),
            off,
            more,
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
        let shown = own.display();
        let Some(program) = own.to_str() else {
            return Err(format!(
                "this program lies in {shown}, which is not UTF-8{NOTHING}"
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
            "this program lies in {shown}, and bark would not know a hook for it as its own again \
            ({why}){NOTHING}"
        ))
    }

    /// What goes under `PreInvocation`.
    fn render(&self) -> Value {
        let command = format!("{} hook", quoted(&self.program));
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
        let program = command.and_then(|command| command.strip_suffix(" hook"));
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
            as_now: *hooks == handler.render(),
            handler,
            off,
        })
    }
}

/// As somebody would type it in a shell.
fn shown(args: &[&str]) -> String {
    let quoted = args.iter().map(|arg| quoted(arg));
    quoted.collect::<Vec<_>>().join(" ")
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

/// Whether a program with this path has this name, wherever it is.
fn is_named(path: impl AsRef<Path>, name: &str) -> bool {
    let path = path.as_ref();
    path.is_absolute() && path.file_name().is_some_and(|its| its == name)
}

/// What a file of Antigravity holds. One that is not there holds nothing, and neither does an empty one:
/// Antigravity takes it so. The error is what is the matter with the file.
fn read(file: &Path) -> Result<Object, String> {
    let text = match fs::read(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !file.is_symlink() => {
            return Ok(Object::new());
        }
        text => text.map_err(|error| format!("{} cannot be read: {error}", file.display()))?,
    };
    if text.iter().all(u8::is_ascii_whitespace) {
        return Ok(Object::new());
    }
    // Only the place: what serde says about a wrong value repeats that value.
    serde_json::from_slice(&text).map_err(|error| {
        format!(
            "{} is not the JSON that Antigravity keeps there, at line {}",
            file.display(),
            error.line()
        )
    })
}

/// Puts bark's hook into the file of the hooks, or takes it out. It judges what it loads once more: time
/// went by since the file was looked at, and `agy` ran. The error is what is the matter.
fn rewrite(file: &Path, handler: Option<&Handler>) -> Result<(), String> {
    let mut all = read(file)?;
    let had = match Hook::of(&all) {
        Hook::Foreign(why) => return Err(not_written(file, why).what),
        Hook::Own { .. } => true,
        Hook::Missing => false,
    };
    match (handler, all.get_mut("bark")) {
        (None, _) if !had => return Ok(()),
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
    store(file, &all, !had)
}

/// Writes the file whole, in the place where it really is: a link stays a link. With `copies`, what was there
/// is kept beside it, once.
fn store(file: &Path, all: &Object, copies: bool) -> Result<(), String> {
    let cannot =
        |path: &Path, error: io::Error| format!("cannot write {}: {error}", path.display());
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
    let beside = |end: &str| {
        let mut path = target.clone().into_os_string();
        path.push(end);
        PathBuf::from(path)
    };
    // Only once, so that it stays the one from before bark.
    let copy = beside(".before-bark");
    if copies && target.exists() && !copy.exists() {
        fs::copy(&target, &copy).map_err(|error| cannot(&copy, error))?;
    }
    // A window reads the file at any time, so it is never there in part.
    let new = beside(".bark-new");
    let text = format!("{:#}\n", Value::Object(all.clone()));
    let write = || {
        let mut written = File::create(&new)?;
        written.set_permissions(mode)?;
        written.write_all(text.as_bytes())?;
        written.sync_all()
    };
    write().map_err(|error| cannot(&new, error))?;
    fs::rename(&new, &target).map_err(|error| cannot(&target, error))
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
fn through_agy(servers: &Path, bark: Option<&str>) -> Result<(), String> {
    if let Some(link) = linked(servers, bark) {
        return Err(link.refusal());
    }
    let args = asked(bark);
    agy(&args)?;
    let though = format!("though `agy {}` did not fail", shown(&args));
    let server = Server::read(servers, bark).map_err(|why| format!("{why}, {though}"))?;
    match (bark, server) {
        (None, Server::Missing) => Ok(()),
        (Some(_), Server::Bark(entry)) if entry.is_this && !entry.off => Ok(()),
        (None, _) => Err(format!("bark is still in Antigravity, {though}")),
        (Some(_), _) => Err(format!("bark is still not in Antigravity, {though}")),
    }
}

/// Runs `agy`, from a folder that is no project, and without an update of Antigravity on the way: this shall
/// change nothing but what it says.
fn agy(args: &[&str]) -> Result<(), String> {
    let ran = Command::new("agy")
        .args(args)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        .current_dir("/")
        .stdin(Stdio::null())
        .output();
    let ran = ran.map_err(|error| {
        format!("`agy` does not start: {error}. Is Antigravity installed, and on the PATH?")
    })?;
    if ran.status.success() {
        return Ok(());
    }
    let why = foreign(&String::from_utf8_lossy(&ran.stderr));
    Err(format!("`agy {}` failed: {why}", shown(args)))
}

/// Words that are not bark's, for one line on a terminal. Whatever they are, they move nothing on the screen
/// of whoever reads them, and do not turn the line around.
fn foreign(words: &str) -> String {
    let moves = |c: char| {
        let turns = matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        c.is_control() || turns
    };
    let calm = |c: char| if moves(c) { ' ' } else { c };
    let words: String = words.chars().map(calm).collect();
    words.trim().chars().take(300).collect()
}
