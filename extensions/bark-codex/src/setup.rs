//! Puts bark into Codex, and takes it out again: one server, which `codex mcp` keeps. The file belongs to
//! Codex, so this only reads it, and whatever is odd stops it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{Map, Value};

use crate::Result;

/// Not `mcp list`: that one asks every server of the user that is reached over the network, and waits for it.
const GET: [&str; 4] = ["mcp", "get", "bark", "--json"];
/// The last line that `codex mcp get` writes when there is no such server, as Codex 0.180.0 does. A warning may
/// come before it. Nothing else counts as "no bark": after a wrong one, `add` would replace an entry.
const NO_SERVER: &str = "Error: No MCP server named 'bark' found.";
const REMOVE: [&str; 3] = ["mcp", "remove", "bark"];

/// Codex gives a server only a few variables, and not this one. So an entry names the place of a Codex
/// that is kept somewhere else, and bark can reach that Codex.
const PLACE: &str = "CODEX_HOME";

const OTHER: &str = "Codex has another server with the name bark, so nothing changed";

/// The entry named `bark` among the servers of Codex.
#[derive(PartialEq)]
enum Server {
    Missing,
    /// It starts another bark, or names another place of Codex. `add` would replace it without a word.
    Old {
        command: String,
    },
    Current {
        enabled: bool,
    },
}

/// Takes bark out of Codex, and says what came of it. With a bark only if somebody named one: the entry goes
/// whichever bark it starts.
pub fn remove(program: Option<&Path>) -> Result<String> {
    program.map(checked).transpose()?;
    let place = place()?;
    let found = || server(None, place.as_deref());
    if found()? == Server::Missing {
        return Ok("bark is not in Codex.\n".into());
    }
    codex(&REMOVE)?;
    if found()? != Server::Missing {
        return Err(still("in", &REMOVE));
    }
    Ok("bark is no longer in Codex. Sessions that are open now keep it until they end.\n".into())
}

/// Shows what bark needs in Codex, or adds it, and says what came of it.
pub fn setup(write: bool, program: &Path) -> Result<String> {
    let program = checked(program)?;
    let place = place()?;
    let place = place.as_deref();
    let found = || server(Some(program), place);
    let settings = settings(place)?;
    let replaced = match found()? {
        Server::Missing => None,
        Server::Current { enabled: true } => return Ok("bark is already in Codex.\n".into()),
        Server::Current { enabled: false } => {
            return Ok(format!(
                "bark is already in Codex, but turned off there: its server has `enabled = false` in {}.\n",
                settings.display()
            ));
        }
        Server::Old { command } => {
            if let Some(why) = stays(&settings, &command) {
                let command = quoted(&command);
                let starts =
                    format!("server `bark` in Codex starts {command}, and it is left alone");
                return if write {
                    Err(format!("the {starts}, so nothing changed: {why}").into())
                } else {
                    Ok(format!("The {starts}: {why}.\n"))
                };
            }
            Some(command)
        }
    };
    let add = add(program, place);
    if !write {
        return Ok(plan(&add, replaced.as_deref(), &settings));
    }
    codex(&add)?;
    if found()? != (Server::Current { enabled: true }) {
        return Err(still("not in", &add));
    }
    // `add` wrote a new entry: comments in the old one are gone with it.
    let replaced =
        replaced.map(|command| format!(", in place of the one that started {}", quoted(&command)));
    Ok(format!(
        "bark is in Codex now{}. New sessions have its tools, and sessions that were open before \
        must be started again.\n\
        bark cannot wake a Codex session yet: it sees its mail when it calls `inbox`.\n",
        replaced.unwrap_or_default()
    ))
}

/// Why the entry of another bark stays as it is, if it must: `codex mcp add` writes a new one, and all that
/// somebody set for the old one would be gone. `codex mcp get` shows only some of it, so this reads the file.
/// A file holds no defaults: whatever the entry has beyond what `add` writes is somebody's.
fn stays(settings: &Path, command: &str) -> Option<String> {
    // Codex reads more files than this one. Nobody here has seen what `add` does to an entry from another.
    let elsewhere = |why: &str| {
        let settings = settings.display();
        Some(format!(
            "Codex does not have it from {settings}, which {why}"
        ))
    };
    let text = match fs::read_to_string(settings) {
        Ok(text) => text,
        Err(error) => return elsewhere(&format!("cannot be read ({error})")),
    };
    let Ok(file) = text.parse::<toml::Table>() else {
        return elsewhere("is not TOML");
    };
    let entry = file
        .get("mcp_servers")
        .and_then(|servers| servers.get("bark"));
    let starts =
        |entry: &&toml::Table| entry.get("command").and_then(toml::Value::as_str) == Some(command);
    let Some(entry) = entry.and_then(toml::Value::as_table).filter(starts) else {
        return elsewhere("has no such entry");
    };
    let own = |(name, value): &(&String, &toml::Value)| match name.as_str() {
        "command" | "args" => false,
        "env" => value
            .as_table()
            .is_none_or(|env| env.keys().any(|name| name != PLACE)),
        _ => true,
    };
    let mut names: Vec<_> = entry.iter().filter(own).map(|(name, _)| name).collect();
    // Not as the file has them, nor as this program was built.
    names.sort_unstable();
    (!names.is_empty()).then(|| {
        let names = names.iter().map(|name| format!("`{}`", quoted(name)));
        let names = names.collect::<Vec<_>>().join(", ");
        format!(
            "somebody set {names} for it, which `codex mcp add` would drop. `setup --remove` takes it out"
        )
    })
}

fn still(what: &str, asked: &[impl AsRef<str>]) -> Box<dyn std::error::Error> {
    format!(
        "bark is still {what} Codex, though `codex {}` did not fail",
        shown(asked)
    )
    .into()
}

fn plan(add: &[String], replaced: Option<&str>, settings: &Path) -> String {
    let replaced = replaced.map(|command| {
        let command = quoted(command);
        format!("It would replace the server `bark` that is there now, which starts {command}.\n")
    });
    format!(
        "bark needs a server in Codex. Nothing has changed yet.\n\n\
        The server:\n\ncodex {}\n\n\
        Codex keeps it in {}.\n{}\
        `setup --write` adds it, and `setup --remove` takes it out again.\n",
        shown(add),
        settings.display(),
        replaced.unwrap_or_default(),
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

/// The file in which Codex keeps the servers of its user.
fn settings(place: Option<&str>) -> Result<PathBuf> {
    let folder = match place {
        Some(place) => PathBuf::from(place),
        None => std::env::home_dir()
            .ok_or("HOME is not set")?
            .join(".codex"),
    };
    Ok(folder.join("config.toml"))
}

/// Text that somebody else wrote, as bark shows it among its own words: a file that Codex reads, or Codex about
/// such a file. Whatever could start a line or move the cursor is written out.
fn visible(text: &str) -> String {
    let mut seen = String::new();
    for it in text.chars() {
        if it != '\\' && (it.is_alphanumeric() || it == ' ' || it.is_ascii_graphic()) {
            seen.push(it);
        } else {
            seen.extend(it.escape_default());
        }
    }
    seen
}

/// The same as one word, in quotes unless it is plain.
fn quoted(text: &str) -> String {
    shown(&[visible(text)])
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

/// The path of bark as an entry may have it. Codex starts it from the folder of each session and with a PATH of
/// its own, so only a full path says which file is meant. And it must be there: Codex does not say when it is not.
fn checked(program: &Path) -> Result<&str> {
    let path = program.to_str().ok_or("the path of bark is not UTF-8")?;
    if !program.is_absolute() {
        return Err(format!("{path} is not the full path of bark, so nothing changed").into());
    }
    if !is_bark(path) {
        // It would not know its own entry again.
        return Err(format!("{path} must have the name `bark`, so nothing changed").into());
    }
    if !program.is_file() {
        return Err(format!("{path} is no file, so nothing changed").into());
    }
    Ok(path)
}

/// Asks Codex, which may keep its servers in more than one file.
fn server(program: Option<&str>, place: Option<&str>) -> Result<Server> {
    let ran = ran(&GET)?;
    let wrote = String::from_utf8_lossy(&ran.stderr);
    if !ran.status.success() && wrote.lines().next_back() == Some(NO_SERVER) {
        return Ok(Server::Missing);
    }
    let said = printed(&GET, &ran)?;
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
    if transport.get("type") != Some(&"stdio".into()) {
        return Err(OTHER.into());
    }
    let command = transport.get("command").and_then(Value::as_str);
    let command = command.ok_or_else(|| odd("no `command`"))?;
    let args = transport.get("args").and_then(Value::as_array);
    let args = args.ok_or_else(|| odd("no `args`"))?;
    let names = match transport.get("env") {
        None | Some(Value::Null) => None,
        Some(Value::Object(env)) => match env.get(PLACE) {
            None => None,
            Some(place) => Some(
                place
                    .as_str()
                    .ok_or_else(|| odd("a place that is no text"))?,
            ),
        },
        Some(_) => return Err(odd("an `env` that is no table").into()),
    };
    if !is_bark(command) || args[..] != ["mcp"] {
        return Err(OTHER.into());
    }
    Ok(if Some(command) == program && names == place {
        Server::Current { enabled }
    } else {
        Server::Old {
            command: command.into(),
        }
    })
}

/// Has `codex` do it, and gives what it printed.
fn codex(args: &[impl AsRef<str>]) -> Result<String> {
    printed(args, &ran(args)?)
}

/// However it ended.
fn ran(args: &[impl AsRef<str>]) -> Result<Output> {
    let mut codex = Command::new("codex");
    codex
        .args(args.iter().map(AsRef::as_ref))
        .stdin(Stdio::null());
    // Codex lays the settings of a project over the user's: of the folder it runs in and those above it, if
    // the user trusts them. But it writes only the user's. From the root it reads what it writes, so setup
    // sees what it changes. No option of Codex 0.180.0 turns that off.
    codex.current_dir("/");
    let ran = codex.output().map_err(|error| {
        format!("`codex` does not start: {error}. Is Codex installed, and on the PATH?")
    })?;
    Ok(ran)
}

fn printed(args: &[impl AsRef<str>], ran: &Output) -> Result<String> {
    if ran.status.success() {
        return Ok(String::from_utf8_lossy(&ran.stdout).into_owned());
    }
    // Codex repeats what its files say. Led in and moved in, no line of it reads as one of bark.
    let why = String::from_utf8_lossy(&ran.stderr);
    let lines = why.trim().lines().map(|line| match visible(line) {
        line if line.is_empty() => "\n".into(),
        line => format!("\n    {line}"),
    });
    let (asked, lines) = (shown(args), lines.collect::<String>());
    Err(format!("`codex {asked}` failed. Codex said:{lines}").into())
}
