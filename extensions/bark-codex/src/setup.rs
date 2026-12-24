//! Puts bark into Codex, and takes it out again: one server, which `codex mcp` keeps. The file belongs to
//! Codex, so this never writes it, and whatever is odd stops it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Map, Value};

use crate::Result;

/// Not `mcp list`: that one asks every server of the user that is reached over the network, and waits for it.
const GET: [&str; 4] = ["mcp", "get", "bark", "--json"];
/// How `codex mcp get` starts its answer when there is no such server. Any other failure is not "no bark".
const NO_SERVER: &str = "No MCP server named";
const REMOVE: [&str; 3] = ["mcp", "remove", "bark"];

/// Codex gives a server only a few variables, and not this one. So an entry names the place of a Codex
/// that is kept somewhere else, and bark can reach that Codex.
const PLACE: &str = "CODEX_HOME";

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    Write,
    Remove,
}

/// The entry named `bark` among the servers of Codex.
#[derive(PartialEq)]
enum Server {
    Missing,
    /// It starts another bark, or names another place of Codex. `add` would replace it without a word.
    Old {
        command: String,
        /// What somebody set for it, which `add` would drop.
        own: Vec<String>,
    },
    Current {
        enabled: bool,
    },
}

/// What it says when it is done.
pub fn setup(change: Change, program: &Path) -> Result<String> {
    let program = program.to_str().ok_or("the path of bark is not UTF-8")?;
    if !is_bark(program) {
        // It would not know its own entry again.
        return Err(format!("{program} must have the name `bark`, so nothing changed").into());
    }
    let place = place()?;
    let add = add(program, place.as_deref());
    let found = || server(program, place.as_deref());
    Ok(match (change, found()?) {
        (Change::Remove, Server::Missing) => "bark is not in Codex.\n".into(),
        (Change::Remove, _) => {
            codex(&REMOVE)?;
            if found()? != Server::Missing {
                return Err(still("in", &REMOVE));
            }
            "bark is no longer in Codex. Sessions that are open now keep it until they end.\n"
                .into()
        }
        (_, Server::Current { enabled: true }) => "bark is already in Codex.\n".into(),
        (_, Server::Current { enabled: false }) => format!(
            "bark is already in Codex, but turned off there: its server has `enabled = false` in {}.\n",
            settings(place.as_deref())?.display()
        ),
        (Change::Show, Server::Old { command, own }) if !own.is_empty() => format!(
            "The server `bark` in Codex starts {command}, and somebody set {} for it, which `codex mcp \
            add` would drop. So it is left alone. `setup --remove` takes it out.\n",
            named(&own),
        ),
        (_, Server::Old { own, .. }) if !own.is_empty() => {
            return Err(format!(
                "somebody set {} for the server `bark` in Codex, which would be lost, so nothing \
                changed. `setup --remove` takes it out",
                named(&own)
            )
            .into());
        }
        (Change::Show, before) => plan(&add, &before, &settings(place.as_deref())?),
        (Change::Write, _) => {
            codex(&add)?;
            if found()? != (Server::Current { enabled: true }) {
                return Err(still("not in", &add));
            }
            "bark is in Codex now. New sessions have its tools, and sessions that were open before \
            must be started again.\n\
            bark cannot wake a Codex session yet: it sees its mail when it calls `inbox`.\n"
                .into()
        }
    })
}

/// Such as "`env`, `cwd`".
fn named(names: &[String]) -> String {
    let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
    names.join(", ")
}

fn still(what: &str, asked: &[impl AsRef<str>]) -> Box<dyn std::error::Error> {
    format!(
        "bark is still {what} Codex, though `codex {}` did not fail",
        shown(asked)
    )
    .into()
}

fn plan(add: &[String], before: &Server, settings: &Path) -> String {
    let replaced = match before {
        Server::Old { command, .. } => {
            format!(
                "It would replace the server `bark` that is there now, which starts {command}.\n"
            )
        }
        _ => String::new(),
    };
    format!(
        "bark needs a server in Codex. Nothing has changed yet.\n\n\
        The server:\n\ncodex {}\n\n\
        Codex keeps it in {}.\n{replaced}\
        `setup --write` adds it, and `setup --remove` takes it out again.\n",
        shown(add),
        settings.display(),
    )
}

/// What `codex` gets to add the server.
fn add(program: &str, place: Option<&str>) -> Vec<String> {
    let mut add = vec!["mcp".to_owned(), "add".into(), "bark".into()];
    if let Some(place) = place {
        add.extend(["--env".into(), format!("{PLACE}={place}")]);
    }
    add.extend(["--".into(), program.into(), "mcp".into()]);
    add
}

/// Where this Codex is kept, if not in the usual place.
fn place() -> Result<Option<String>> {
    let Some(place) = std::env::var_os(PLACE).filter(|place| !place.is_empty()) else {
        return Ok(None);
    };
    // A server reads it, in a folder of its own.
    if !Path::new(&place).is_absolute() {
        return Err(format!("{PLACE} is not a full path, so nothing changed").into());
    }
    let place = place.into_string();
    Ok(Some(place.map_err(|_| {
        format!("{PLACE} is not UTF-8, so nothing changed")
    })?))
}

/// The file in which Codex keeps its servers. Only to name it.
fn settings(place: Option<&str>) -> Result<PathBuf> {
    let folder = match place {
        Some(place) => PathBuf::from(place),
        None => std::env::home_dir()
            .ok_or("HOME is not set")?
            .join(".codex"),
    };
    Ok(folder.join("config.toml"))
}

/// As somebody would type it in a shell.
fn shown(args: &[impl AsRef<str>]) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+=".contains(c);
    let quoted = args.iter().map(|arg| match arg.as_ref() {
        arg if !arg.is_empty() && arg.chars().all(plain) => arg.into(),
        arg => format!("'{}'", arg.replace('\'', r"'\''")),
    });
    quoted.collect::<Vec<_>>().join(" ")
}

/// Whether a program with this path is bark, wherever it is.
fn is_bark(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name == "bark")
}

/// Asks Codex, which may keep its servers in more than one file.
fn server(program: &str, place: Option<&str>) -> Result<Server> {
    let said = match codex(&GET) {
        Ok(said) => said,
        Err(Failed::By(why)) if why.contains(NO_SERVER) => return Ok(Server::Missing),
        Err(error) => return Err(error.into()),
    };
    let odd = |why: &str| {
        let asked = shown(&GET);
        format!("`codex {asked}` said something else than expected ({why}), so nothing changed")
    };
    let server: Map<String, Value> =
        serde_json::from_str(&said).map_err(|error| odd(&error.to_string()))?;
    let enabled = server.get("enabled").and_then(Value::as_bool);
    let enabled = enabled.ok_or_else(|| odd("no `enabled`"))?;
    let transport = server.get("transport").and_then(Value::as_object);
    let transport = transport.ok_or_else(|| odd("no `transport`"))?;
    let other = || "Codex has another server with the name bark, so nothing changed";
    if transport.get("type") != Some(&"stdio".into()) {
        return Err(other().into());
    }
    let command = transport.get("command").and_then(Value::as_str);
    let command = command.ok_or_else(|| odd("no `command`"))?;
    let args = transport.get("args").and_then(Value::as_array);
    let args = args.ok_or_else(|| odd("no `args`"))?;
    let none = Map::new();
    let env = match transport.get("env") {
        None | Some(Value::Null) => &none,
        Some(env) => env
            .as_object()
            .ok_or_else(|| odd("an `env` that is no table"))?,
    };
    let names = match env.get(PLACE) {
        None => None,
        Some(place) => Some(
            place
                .as_str()
                .ok_or_else(|| odd("a place that is no text"))?,
        ),
    };
    if !is_bark(command) || args[..] != ["mcp"] {
        return Err(other().into());
    }
    if command == program && names == place {
        return Ok(Server::Current { enabled });
    }
    // All but what `add` writes itself. Also what a later Codex keeps and this does not know.
    let written = ["name", "type", "command", "args", "env", "disabled_reason"];
    let set = |(name, value): (&String, &Value)| {
        let unset = match value {
            Value::Null => true,
            Value::Bool(enabled) => name == "enabled" && *enabled,
            Value::Array(values) => values.is_empty(),
            Value::Object(_) => name == "transport",
            _ => false,
        };
        (!unset && !written.contains(&name.as_str())).then(|| name.clone())
    };
    let mut own: Vec<_> = server.iter().chain(transport).filter_map(set).collect();
    if env.keys().any(|name| name != PLACE) {
        own.insert(0, "env".into());
    }
    Ok(Server::Old {
        command: command.into(),
        own,
    })
}

/// Why `codex` gave no answer.
enum Failed {
    /// It did not start.
    Missing(String),
    /// What it wrote about its failure.
    By(String),
}

impl From<Failed> for Box<dyn std::error::Error> {
    fn from(failed: Failed) -> Self {
        let (Failed::Missing(why) | Failed::By(why)) = failed;
        why.into()
    }
}

/// What it printed.
fn codex(args: &[impl AsRef<str>]) -> std::result::Result<String, Failed> {
    let mut codex = Command::new("codex");
    codex
        .args(args.iter().map(AsRef::as_ref))
        .stdin(Stdio::null());
    let ran = codex.output().map_err(|error| {
        let why = format!("`codex` does not start: {error}. Is Codex installed, and on the PATH?");
        Failed::Missing(why)
    })?;
    if ran.status.success() {
        return Ok(String::from_utf8_lossy(&ran.stdout).into_owned());
    }
    let why = String::from_utf8_lossy(&ran.stderr);
    Err(Failed::By(format!(
        "`codex {}` failed: {}",
        shown(args),
        why.trim()
    )))
}
