//! Puts bark into Antigravity, and takes it out again: one server, which `agy mcp` keeps, and one hook in a
//! file of Antigravity. Both files belong to somebody else, so whatever is odd stops it, and nothing that they
//! hold is said again.

use std::fs::{self, File, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value, json};

use crate::Result;

const REMOVE: [&str; 3] = ["mcp", "remove", "bark"];

/// In seconds. The hook gives up long before.
const TIMEOUT: u32 = 5;

type Object = Map<String, Value>;

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    Write,
    Remove,
}

/// The entry named `bark` among the servers of Antigravity.
#[derive(PartialEq)]
enum Server {
    Missing,
    /// It starts another bark. `agy mcp add` writes a new entry, so what it would not keep is named here.
    Old {
        more: Vec<&'static str>,
    },
    Current {
        off: bool,
    },
}

/// The entry named `bark` among the hooks of Antigravity.
#[derive(Clone, Copy, PartialEq)]
enum Hook {
    Missing,
    Own {
        /// It runs this program, in the place where it is now.
        current: bool,
        off: bool,
    },
}

/// What it says when it is done.
pub fn setup(change: Change, bark: Option<&Path>) -> Result<String> {
    let folder = folder()?;
    let (servers, hooks) = (folder.join("mcp_config.json"), folder.join("hooks.json"));
    let bark = match (bark, change) {
        (Some(bark), _) => Some(checked(bark)?),
        // What is taken out is known without it.
        (None, Change::Remove) => None,
        (None, _) => Some(beside()?),
    };
    if change == Change::Remove {
        return remove(&servers, &hooks);
    }
    let bark = bark.as_deref().unwrap_or_default();
    let wanted = wanted()?;

    // Both are read before anything changes.
    let server = server(&servers, Some(bark))?;
    let hook = hook(&hooks, Some(&wanted))?;
    let add = ["mcp", "add", "bark", "--", bark, "mcp"];
    let replaces = match &server {
        Server::Current { .. } => None,
        Server::Missing => Some(false),
        Server::Old { more } if more.is_empty() => Some(true),
        Server::Old { more } => {
            let file = servers.display();
            let starts =
                format!("server `bark` in {file} starts another bark, and it is left alone");
            let why = format!(
                "it has {}, which `agy mcp add` would not keep. `setup --remove` takes it out",
                more.join(" and ")
            );
            return match change {
                Change::Write => Err(format!("the {starts}, so nothing changed: {why}").into()),
                _ => Ok(format!("The {starts}: {why}.\n")),
            };
        }
    };
    if replaces.is_some() && servers.is_symlink() {
        return Err(link(&servers, "add"));
    }
    let mut notes = String::new();
    if server == (Server::Current { off: true }) {
        notes.push_str("Its server is turned off there: `agy mcp enable bark` turns it on.\n");
    }
    if let Hook::Own { off: true, .. } = hook {
        let file = hooks.display();
        notes.push_str(&format!(
            "Its hook is turned off there: `enabled` is false for it in {file}.\n"
        ));
    }
    let has_hook = matches!(hook, Hook::Own { current: true, .. });
    if replaces.is_none() && has_hook {
        return Ok(format!("bark is already in Antigravity.\n{notes}"));
    }
    if change == Change::Show {
        let plan = plan(&add, replaces == Some(true), &servers, &hooks, &wanted);
        return Ok(format!("{plan}{notes}"));
    }
    if replaces.is_some() {
        agy(&add)?;
        if self::server(&servers, Some(bark))? != (Server::Current { off: false }) {
            return Err(still("not in", &add));
        }
    }
    if !has_hook {
        write(&hooks, Some(&wanted))?;
    }
    Ok(format!(
        "bark is in Antigravity now. New windows have its tools, and windows that were open before must be \
        started again.\n\
        Antigravity asks before the first call of each tool whether it may call it. After its first call, a \
        window is told at each prompt how much mail is unread.\n\
        bark cannot wake an Antigravity window yet.\n{notes}"
    ))
}

fn remove(servers: &Path, hooks: &Path) -> Result<String> {
    let server = server(servers, None)?;
    let hook = hook(hooks, None)?;
    if server == Server::Missing && hook == Hook::Missing {
        return Ok("bark is not in Antigravity.\n".into());
    }
    if server != Server::Missing {
        if servers.is_symlink() {
            return Err(link(servers, "remove"));
        }
        agy(&REMOVE)?;
        if self::server(servers, None)? != Server::Missing {
            return Err(still("in", &REMOVE));
        }
    }
    if hook != Hook::Missing {
        write(hooks, None)?;
    }
    Ok(
        "bark is no longer in Antigravity. Windows that are open now keep it until they end.\n"
            .into(),
    )
}

/// Where Antigravity keeps what its user set. It finds the place through `HOME` alone.
fn folder() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let home = home.filter(|home| home.is_absolute());
    let home = home.ok_or("HOME is not a full path, so nothing changed")?;
    Ok(home.join(".gemini/config"))
}

/// The bark that somebody named. Antigravity starts it from a folder of its own, so only a full path finds it.
fn checked(bark: &Path) -> Result<String> {
    let shown = bark.display();
    let odd = |why: &str| format!("`--bark` {why}, so nothing changed: {shown}");
    if !bark.is_absolute() {
        return Err(odd("is not a full path").into());
    }
    let Ok(found) = fs::metadata(bark) else {
        return Err(odd("is not there").into());
    };
    if !found.is_file() {
        return Err(odd("is not a file").into());
    }
    if !is_named(bark, "bark") {
        // It would not know its own entry again.
        return Err(odd("does not have the name `bark`").into());
    }
    let bark = bark.to_str().ok_or_else(|| odd("is not UTF-8"))?;
    Ok(bark.into())
}

/// The bark that lies next to this program, where the installer puts both.
fn beside() -> Result<String> {
    let own = std::env::current_exe()?;
    let mut bark = own.with_file_name("bark");
    if !bark.is_file() {
        // On a Mac, a program that was started through a link is named by the link.
        bark = own
            .canonicalize()
            .map_or(bark, |real| real.with_file_name("bark"));
    }
    if bark.is_file() {
        let bark = bark.into_os_string().into_string();
        return bark.map_err(|_| "the path of bark is not UTF-8, so nothing changed".into());
    }
    let missing = bark.display();
    Err(
        format!("there is no bark next to this program: {missing}. Name yours with `--bark`")
            .into(),
    )
}

/// What Antigravity shall run before a model call: this program, where it is now.
fn wanted() -> Result<Value> {
    let own = std::env::current_exe()?;
    let shown = own.display();
    let Some(program) = own.to_str() else {
        return Err(format!(
            "this program lies in {shown}, which is not UTF-8, so nothing changed"
        )
        .into());
    };
    if program.contains('~') {
        // It puts the home of the user there, before a shell sees the command.
        return Err(format!(
            "this program lies in {shown}, and Antigravity would take the `~` in a hook for your home, so \
            nothing changed"
        )
        .into());
    }
    let command = format!("{} hook", quoted(program));
    Ok(json!([{"type": "command", "command": command, "timeout": TIMEOUT}]))
}

fn link(servers: &Path, what: &str) -> Box<dyn std::error::Error> {
    format!(
        "{} is a link, and `agy mcp {what}` would put a file of its own in its place, so nothing changed",
        servers.display()
    )
    .into()
}

fn still(what: &str, asked: &[&str]) -> Box<dyn std::error::Error> {
    format!(
        "bark is still {what} Antigravity, though `agy {}` did not fail",
        shown(asked)
    )
    .into()
}

fn plan(add: &[&str], replaces: bool, servers: &Path, hooks: &Path, wanted: &Value) -> String {
    let replaces = match replaces {
        true => {
            "It would replace the server `bark` that is there now, which starts another bark.\n"
        }
        false => "",
    };
    format!(
        "bark needs a server and a hook in Antigravity. Nothing has changed yet.\n\n\
        The server:\n\nagy {}\n\n\
        Antigravity keeps it in {}.\n{replaces}\n\
        The hook, in {}:\n\n{:#}\n\n\
        `setup --write` adds what is missing, and `setup --remove` takes it out again.\n",
        shown(add),
        servers.display(),
        hooks.display(),
        json!({"bark": {"PreInvocation": wanted}}),
    )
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

fn server(file: &Path, program: Option<&str>) -> Result<Server> {
    let odd = || format!("{} is not as expected, so nothing changed", file.display());
    let all = read(file)?.unwrap_or_default();
    let servers = match all.get("mcpServers") {
        None => return Ok(Server::Missing),
        Some(servers) => servers.as_object().ok_or_else(odd)?,
    };
    let Some(server) = servers.get("bark") else {
        return Ok(Server::Missing);
    };
    let command = server.get("command").and_then(Value::as_str);
    let command = command.filter(|command| is_named(command, "bark"));
    let is_remote = ["url", "serverUrl"]
        .iter()
        .any(|key| server.get(key).is_some());
    let (Some(command), Some(server), false) = (command, server.as_object(), is_remote) else {
        return Err(other(file));
    };
    if server.get("args") != Some(&json!(["mcp"])) {
        return Err(other(file));
    }
    let off = server.get("disabled") == Some(&Value::Bool(true));
    if program == Some(command) {
        return Ok(Server::Current { off });
    }
    // Only what this program names itself, and never a word from the file.
    let mut more = Vec::new();
    if off {
        more.push("`disabled`");
    }
    if server.contains_key("env") {
        more.push("`env`");
    }
    let known = |(key, value): (&String, &Value)| match key.as_str() {
        "command" | "args" | "env" => true,
        "disabled" => value.is_boolean(),
        _ => false,
    };
    if !server.iter().all(known) {
        more.push("something that this program does not know");
    }
    Ok(Server::Old { more })
}

fn other(file: &Path) -> Box<dyn std::error::Error> {
    format!(
        "{} has another server with the name bark, so nothing changed",
        file.display()
    )
    .into()
}

/// What is under the name `bark` among the hooks. Antigravity lets every program choose a name there.
fn hook(file: &Path, wanted: Option<&Value>) -> Result<Hook> {
    let all = read(file)?.unwrap_or_default();
    let Some(entry) = all.get("bark") else {
        return Ok(Hook::Missing);
    };
    let own = entry.as_object().and_then(|entry| {
        let known = |(key, value): (&String, &Value)| match key.as_str() {
            "enabled" => value.is_boolean(),
            "PreInvocation" => {
                matches!(value.as_array(), Some(hooks) if hooks.len() == 1 && is_own(&hooks[0]))
            }
            _ => false,
        };
        let hooks = entry.get("PreInvocation")?;
        entry.iter().all(known).then_some(Hook::Own {
            current: Some(hooks) == wanted,
            off: entry.get("enabled") == Some(&Value::Bool(false)),
        })
    });
    own.ok_or_else(|| {
        format!(
            "{} has something else under the name bark, so nothing changed",
            file.display()
        )
        .into()
    })
}

/// Whether the hook runs this program and nothing else, wherever the program was then.
fn is_own(hook: &Value) -> bool {
    let Some(hook) = hook.as_object() else {
        return false;
    };
    let known = |(key, value): (&String, &Value)| match key.as_str() {
        "type" => value == "command",
        "command" => {
            let program = value.as_str().and_then(|it| it.strip_suffix(" hook"));
            let program = program.and_then(unquoted);
            program.is_some_and(|program| is_named(&program, "bark-agy"))
        }
        "timeout" => value.is_u64(),
        _ => false,
    };
    hook.contains_key("command") && hook.iter().all(known)
}

fn read(file: &Path) -> Result<Option<Object>> {
    let text = match fs::read(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !file.is_symlink() => {
            return Ok(None);
        }
        text => text.map_err(|error| format!("{}: {error}", file.display()))?,
    };
    // Antigravity takes an empty file for one with nothing in it.
    if text.iter().all(u8::is_ascii_whitespace) {
        return Ok(Some(Object::new()));
    }
    let object = serde_json::from_slice(&text);
    // Only the place: what serde says about a wrong value repeats that value.
    let object = object.map_err(|error| {
        format!(
            "{} is left alone: it is not the JSON that Antigravity keeps there, at line {}",
            file.display(),
            error.line()
        )
    })?;
    Ok(Some(object))
}

/// Puts bark's hook into the file, or takes it out. It reads the file again, because `agy` ran since.
fn write(file: &Path, wanted: Option<&Value>) -> Result<()> {
    let had = hook(file, wanted)? != Hook::Missing;
    let mut all = read(file)?.unwrap_or_default();
    match wanted {
        Some(wanted) => {
            let entry = all.entry("bark").or_insert_with(|| json!({}));
            // Not `enabled`: somebody may have turned the hook off.
            entry["PreInvocation"] = wanted.clone();
        }
        None => {
            all.shift_remove("bark");
        }
    }
    let (target, mode) = match fs::canonicalize(file) {
        Ok(target) => {
            // Only once, so that it stays the one from before.
            let copy = file.with_file_name("hooks.json.before-bark");
            if !had && !copy.exists() {
                fs::copy(&target, &copy)
                    .map_err(|error| format!("cannot write {}: {error}", copy.display()))?;
            }
            let mode = fs::metadata(&target)?.permissions();
            (target, mode)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(file.parent().unwrap_or(file))?;
            (file.into(), Permissions::from_mode(0o600))
        }
        Err(error) => return Err(error.into()),
    };
    // A window reads it at any time, so it is never there in part.
    let new = target.with_file_name("hooks.json.bark-new");
    let text = format!("{:#}\n", Value::Object(all));
    let mut written = File::create(&new)?;
    written.set_permissions(mode)?;
    written.write_all(text.as_bytes())?;
    written.sync_all()?;
    fs::rename(new, target)?;
    Ok(())
}

/// Has `agy` change its servers. From a folder that is no project, and without an update of Antigravity on the
/// way: this shall change nothing but what it says.
fn agy(args: &[&str]) -> Result<()> {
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
    let why = String::from_utf8_lossy(&ran.stderr);
    // Whatever it writes, it moves nothing on the screen of whoever reads this.
    let why: String = why
        .trim()
        .chars()
        .take(300)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    Err(format!("`agy {}` failed: {why}", shown(args)).into())
}
