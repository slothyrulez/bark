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
const NOT_THIS: &str = "its command is not `exec`, the full path of a `bark-agy`, and `hook`";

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
    let has_hook = match hook {
        Hook::Foreign(why) => return Err(not_written(&files.hooks, why).refusal()),
        Hook::Own { .. } => true,
        Hook::Missing => false,
    };
    // What a bark has more than bark writes. Only a bark goes: another server of that name stays, and it is said.
    let (more, stays) = match &server {
        Server::Bark(entry) => (Some(&entry.more), String::new()),
        Server::Missing => (None, String::new()),
        Server::Foreign(why) => {
            let what = not_barks(&files.servers, why).what;
            let what = what.strip_prefix("the ").unwrap_or(&what);
            let stays = format!("The {what} and stays: take it out by hand if it shall go.\n");
            (None, stays)
        }
    };
    if more.is_none() && !has_hook {
        return Ok(format!("bark is not in Antigravity.\n{stays}"));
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
            bark.display()
        ));
    }
    if !runs(&bark) {
        return Err(format!(
            "the bark next to this program cannot be run: {}. Name yours with `--bark`",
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
fn not_barks(servers: &Path, why: &str) -> Blocker {
    Blocker {
        what: format!(
            "the server `bark` in {} is not bark's ({why})",
            servers.display()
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
    Keep {
        off: bool,
    },
    Write {
        /// What kind of hook of bark is there now, if one is.
        replaces: Option<&'static str>,
        off: bool,
    },
    Blocked(Blocker),
}

impl<'a> Plan<'a> {
    /// The error is what it could not read.
    fn of(files: &'a Files, bark: &'a str, handler: &'a Handler) -> Result<Self, String> {
        let servers = &files.servers;
        let server = match Server::read(servers, Some(bark))? {
            Server::Foreign(why) => ServerStep::Blocked(not_barks(servers, why)),
            Server::Bark(entry) if entry.is_this => ServerStep::Keep { off: entry.off },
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
                replaces: None,
                off: false,
            },
            Hook::Own {
                handler: its,
                timeout,
                as_now,
                off,
            } => {
                let replaces = if its != *handler {
                    Some("for this program in another place")
                } else if timeout != Some(TIMEOUT) {
                    Some("with another `timeout`")
                } else if !as_now {
                    Some("in another form")
                } else {
                    None
                };
                match replaces {
                    None => HookStep::Keep { off },
                    Some(_) => HookStep::Write { replaces, off },
                }
            }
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
                let replaces = replaces.map(|kind| {
                    format!("\nIt would replace a hook of bark {kind} that is there now.\n")
                });
                let replaces = replaces.unwrap_or_default();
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
        // Somebody may have changed it on purpose, such as its time limit.
        let replaced = match self.hook {
            HookStep::Write {
                replaces: Some(kind),
                ..
            } => format!("It replaced a hook of bark {kind} that was there.\n"),
            _ => String::new(),
        };
        Ok(format!(
            "bark is in Antigravity now. New windows have its tools, and windows that were open before must be \
            started again.\n\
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
    off: bool,
    /// What `agy mcp add` would not keep. Only names that this program gives, never a word from the file.
    more: Vec<&'static str>,
}

impl Entry {
    /// Antigravity reads the keys of an entry in any case of their letters, and of two that differ only in that
    /// it takes the last. And where an entry has an address, it goes there and starts nothing. So only an entry
    /// with the keys as Antigravity writes them itself is taken for one that starts a bark.
    fn parse(entry: &Value, bark: Option<&str>) -> Result<Self, &'static str> {
        let entry = entry.as_object().ok_or("it is not an object")?;
        let mut is_all_known = true;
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
                _ => is_all_known = false,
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
        // Over one of these two, Antigravity has no server at all any more.
        let off = match entry.get("disabled") {
            None => false,
            Some(Value::Bool(off)) => *off,
            Some(_) => return Err("its `disabled` is not true or false"),
        };
        if entry.get("env").is_some_and(|env| !env.is_object()) {
            return Err("its `env` is not an object");
        }
        let mut more = Vec::new();
        if off {
            more.push("`disabled`");
        }
        if entry.contains_key("env") {
            more.push("`env`");
        }
        if !is_all_known {
            more.push("something that this program does not know");
        }
        Ok(Self {
            is_this: bark.is_some_and(|bark| Path::new(bark).as_os_str() == command.as_os_str()),
            has_full_path: command.is_absolute(),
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

/// Whether this is a file that can be run. A folder has the same bit.
fn runs(program: &Path) -> bool {
    let runs = |file: fs::Metadata| file.is_file() && file.permissions().mode() & 0o111 != 0;
    fs::metadata(program).is_ok_and(runs)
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

/// Writes the file of the hooks, in the place where it really is: a link stays a link. With `copies`, what was
/// there is kept beside it, once.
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
    // Only once, so that it stays the one from before bark.
    let copy = with_end(&target, ".before-bark");
    if copies && target.exists() && !copy.exists() {
        let before = fs::read(&target).map_err(|error| cannot(&copy, error))?;
        put(&copy, &before, &mode)?;
    }
    let text = format!("{:#}\n", Value::Object(all.clone()));
    put(&target, text.as_bytes(), &mode)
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
        |path: &Path, error: io::Error| format!("cannot write {}: {error}", path.display());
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

/// The `agy` that the PATH names, with its full path: it is started from another folder than this one.
fn program() -> Result<PathBuf, String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut named = std::env::split_paths(&path).map(|folder| folder.join("agy"));
    let found = named.find(|agy| runs(agy));
    let found = found.ok_or("`agy` is not on the PATH. Is Antigravity installed?")?;
    std::path::absolute(&found).map_err(|error| format!("{}: {error}", found.display()))
}

/// Runs `agy`, from a folder that is no project, and without an update of Antigravity on the way: this shall
/// change nothing but what it says.
fn agy(args: &[&str]) -> Result<(), String> {
    let ran = Command::new(program()?)
        .args(args)
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "1")
        .current_dir("/")
        .stdin(Stdio::null())
        .output();
    let ran = ran.map_err(|error| format!("`agy` does not start: {error}"))?;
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
        let turns = matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        c.is_control() || turns
    };
    let calm = |c: char| if moves(c) { ' ' } else { c };
    let words: String = words.chars().map(calm).collect();
    words.trim().chars().take(300).collect()
}
