//! Puts bark into Claude Code, and takes it out again: a server, which `claude mcp` keeps, and hooks
//! in its settings. Both files belong to somebody else, so whatever is odd stops it.

use std::error::Error;
use std::fs::{self, File, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use bark_client::shown::{self, path, said, visible};
use bark_client::{
    ASK_SLACK, Client, Folders, NOT_INSTALLED, NOTHING_TO_DO, STATE_PATIENCE, Unanswered, ask,
    is_version,
};
use serde_json::{Map, Value, json};

use crate::PATIENCE;

/// In seconds, 7 days. Claude Code ends a hook after that.
const WAIT: u32 = 604_800;
/// How long Claude Code may need to say its version, for `state`. bark does not wait longer than
/// `STATE_PATIENCE` for all of `state`, so a change that goes over it does not build.
const AGENT: Duration = Duration::from_secs(5);
const _: () = assert!((AGENT.as_millis() + ASK_SLACK.as_millis()) < STATE_PATIENCE.as_millis());

const ADD: [&str; 6] = ["mcp", "add", "--scope", "user", "bark", "--"];
const REMOVE: [&str; 5] = ["mcp", "remove", "--scope", "user", "bark"];

const EVENTS: [&str; 3] = ["SessionStart", "Stop", "UserPromptSubmit"];

type Object = Map<String, Value>;
type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    Write,
    Remove,
}

/// The entry named `bark` among the servers of Claude Code.
#[derive(PartialEq)]
enum Server {
    Missing,
    /// It starts another bark, which was installed somewhere else. It may have variables.
    Old {
        env: bool,
    },
    Current,
}

pub fn setup(change: Change, program: &Path) -> Result<ExitCode> {
    let (servers, settings) = files()?;
    let program = program.to_str().ok_or("the path of bark is not UTF-8")?;
    if !is_bark(program) {
        // It would not know its own entries again.
        let program = said(program, true);
        return Err(format!("{program} must have the name `bark`, so nothing changed").into());
    }

    // No fault, and nothing else is worth saying then. Only for the question what it would do: whoever wants a
    // change hears below why there is none.
    if change == Change::Show && !is_installed() {
        // Not "is not installed": somebody may reach theirs in another way, and then `--write` fails as well.
        let absent = say("bark finds no Claude Code: `claude` is not on the PATH.\n");
        return absent.map(|_| NOT_INSTALLED.into());
    }
    // Both are read before anything changes.
    let server = server(&servers, program)?;
    let hooks = match change {
        Change::Remove => Vec::new(),
        _ => hooks(program),
    };
    let same = changed(&settings, &hooks)?.is_none();
    let done = same
        && match change {
            Change::Remove => server == Server::Missing,
            _ => server == Server::Current,
        };
    // Also when it only shows: nobody shall say yes to what `--write` then refuses.
    if change != Change::Remove && server == (Server::Old { env: true }) {
        return Err(format!(
            "the server `bark` in {} has an `env`, which would be lost, so nothing changed. \
            `bark setup --remove` takes it out",
            path(&servers)
        )
        .into());
    }
    let similar = similar(&settings)?;
    let say = |text: &str| say(&format!("{text}{similar}"));
    // `--write` says it after it has put bark there. Whoever only asks hears it before.
    let off = || read(&settings).map(|all| all.is_some_and(|all| is_off(&all)));
    match (change, done) {
        (Change::Show, true) => {
            let off = off()?.then(|| {
                let file = path(&settings);
                format!(", but no session can be woken: {file} has `disableAllHooks`")
            });
            let same = format!(
                "bark is already in Claude Code{}.\n",
                off.unwrap_or_default()
            );
            say(&same).map(|_| NOTHING_TO_DO.into())
        }
        (Change::Show, false) => {
            let off = off()?.then(|| {
                let file = path(&settings);
                format!("\nNo session can be woken as long as {file} has `disableAllHooks`.\n")
            });
            say(&(plan(&settings, &hooks, program) + &off.unwrap_or_default()))
        }
        (Change::Remove, true) => say("bark is not in Claude Code.\n"),
        (Change::Remove, false) => {
            if server != Server::Missing {
                claude(&REMOVE)?;
            }
            write(&settings, &hooks)?;
            say(
                "bark is no longer in Claude Code. Sessions that are open now keep it until they end.\n",
            )
        }
        (Change::Write, _) => {
            if matches!(server, Server::Old { .. }) {
                claude(&REMOVE)?;
            }
            if server != Server::Current {
                claude(&add(program))?;
            }
            write(&settings, &hooks)?;
            can_wake(&settings, program)?;
            let first = if done {
                "bark is already in Claude Code."
            } else {
                "bark is in Claude Code now."
            };
            say(&format!(
                "{first} Its node runs, and new sessions can be woken.\n\
                Sessions that were open before must be started again.\n"
            ))
        }
    }
}

/// Where Claude Code keeps its servers, and its settings.
fn files() -> Result<(PathBuf, PathBuf)> {
    let home = std::env::home_dir().ok_or("HOME is not set")?;
    let servers = own_folder().unwrap_or(home).join(".claude.json");
    let settings = claude_folder().ok_or("HOME is not set")?;
    Ok((servers, settings.join("settings.json")))
}

/// Where Claude Code keeps the rest.
fn claude_folder() -> Option<PathBuf> {
    own_folder().or_else(|| Some(std::env::home_dir()?.join(".claude")))
}

fn own_folder() -> Option<PathBuf> {
    let own = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|folder| !folder.is_empty());
    own.map(PathBuf::from)
}

/// For a bug report: first the version of Claude Code, then how bark is set up in it. Only sentences from here:
/// an error of a file names its path and what was found in it, and none of that belongs in a report.
pub fn state(program: &Path) -> Vec<String> {
    let mut lines = vec![format!("agent: {}", agent())];
    let Ok((servers, settings)) = files() else {
        lines.push("Settings: not found".into());
        return lines;
    };
    let program = program.to_string_lossy();
    let server = match server(&servers, &program) {
        Ok(Server::Missing) => "missing",
        Ok(Server::Old { .. }) => "starts another bark than this one",
        Ok(Server::Current) => "starts this bark",
        Err(_) => "not understood",
    };
    let hooks = match changed(&settings, &hooks(&program)) {
        Ok(None) => "as `bark setup` makes them",
        Ok(Some(_)) => "not as `bark setup` makes them",
        Err(_) => "not understood",
    };
    lines.extend([format!("Server: {server}"), format!("Hooks: {hooks}")]);
    if read(&settings).is_ok_and(|all| is_off(&all.unwrap_or_default())) {
        lines.push("All hooks are turned off (`disableAllHooks`).".into());
    }
    lines
}

/// The version in what `claude --version` says, `2.1.7 (Claude Code)`, or why there is none. Only a line that is
/// that as a whole counts: a number somewhere in what Claude Code prints may be anything, also one on a line
/// of its own.
fn agent() -> String {
    let mut claude = Command::new("claude");
    let said = match ask(claude.arg("--version"), AGENT, 1000) {
        Ok(answer) => answer,
        Err(Unanswered::Missing) => return "not found".into(),
        Err(Unanswered::Unstarted) => return "does not start".into(),
        Err(Unanswered::Silent) => return "does not answer".into(),
    };
    let version = |line: &str| {
        let version = line.strip_suffix(" (Claude Code)")?;
        is_version(version).then(|| version.to_owned())
    };
    let version = said.lines().find_map(version);
    version.unwrap_or_else(|| "says nothing".into())
}

fn is_off(settings: &Object) -> bool {
    settings.get("disableAllHooks") == Some(&Value::Bool(true))
}

fn plan(settings: &Path, hooks: &[(&str, Value)], program: &str) -> String {
    let hooks: Object = hooks
        .iter()
        .map(|(event, group)| ((*event).into(), json!([group])))
        .collect();
    // A line for a shell is one only as long as nothing in it had to be written out.
    let server = if visible(program, true) == program {
        "The server:"
    } else {
        "The server, with what a terminal would not show written out, so not to be typed as it stands:"
    };
    format!(
        "bark needs a server and hooks in Claude Code. Nothing has changed yet.\n\n\
        {server}\n\nclaude {}\n\n\
        The hooks, in {}:\n\n{}\n\n\
        `bark setup --write` adds what is missing, and `bark setup --remove` takes it out again.\n",
        shown::command(&add(program)),
        path(settings),
        // The path of bark is in it, and JSON alone writes out only some of what a terminal does not show.
        shown::json(&format!("{:#}", json!({ "hooks": hooks }))),
    )
}

/// What `claude` gets to add the server.
fn add(program: &str) -> Vec<&str> {
    [&ADD[..], &[program, "mcp"]].concat()
}

/// For each event, what bark runs then.
fn hooks(program: &str) -> Vec<(&'static str, Value)> {
    let program = quoted(program);
    let wait = json!({
        "type": "command",
        "command": format!("{program} hook wait"),
        "asyncRewake": true,
        // Without these it says "blocking error" to the agent and "Stop hook feedback" to the user.
        "rewakeMessage": "Nothing failed. This is news from bark:",
        "rewakeSummary": "bark: news",
        "timeout": WAIT,
    });
    let unread = json!({"type": "command", "command": format!("{program} hook unread")});
    vec![
        ("SessionStart", json!({"hooks": [wait]})),
        ("Stop", json!({"hooks": [wait]})),
        ("UserPromptSubmit", json!({"hooks": [unread, wait]})),
    ]
}

/// Claude Code gives the command to a shell. This makes what is written into its settings, and `is_own` knows a
/// hook of bark again by it: for what is only shown there is `shown`, which has other rules.
fn quoted(path: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if path.chars().all(plain) {
        path.into()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Whether the PATH names a `claude` that can be run.
fn is_installed() -> bool {
    let runs = |file: PathBuf| {
        let runs = |file: fs::Metadata| file.is_file() && file.permissions().mode() & 0o111 != 0;
        fs::metadata(file).is_ok_and(runs)
    };
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    // An empty part stands for the folder that this runs in. A `claude` that lies there is nobody's Claude Code.
    let mut folders = std::env::split_paths(&path).filter(|folder| !folder.as_os_str().is_empty());
    folders.any(|folder| runs(folder.join("claude")))
}

/// Whether a program with this path is bark, wherever it is.
fn is_bark(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name == "bark")
}

/// Whether the hook runs bark and nothing else. The user may have made a longer command of it.
fn is_own(hook: &Value) -> bool {
    let command = hook["command"].as_str().unwrap_or_default();
    let program = command
        .strip_suffix(" hook wait")
        .or_else(|| command.strip_suffix(" hook unread"));
    program.is_some_and(|program| {
        let inner = program
            .strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''));
        let path = inner.map_or_else(|| program.into(), |inner| inner.replace(r"'\''", "'"));
        is_bark(&path) && quoted(&path) == program
    })
}

/// Names the hooks that run bark in some other way, which stay as they are.
fn similar(settings: &Path) -> Result<String> {
    let settings = Value::Object(read(settings)?.unwrap_or_default());
    let groups = EVENTS
        .iter()
        .filter_map(|event| settings["hooks"][event].as_array());
    let hooks = groups
        .flatten()
        .filter_map(|group| group["hooks"].as_array());
    let similar = hooks.flatten().filter(|hook| !is_own(hook));
    let commands = similar.filter_map(|hook| hook["command"].as_str());
    Ok(commands
        .filter(|command| command.contains("bark hook ") || command.contains("bark\" hook "))
        .map(|command| {
            // No path: nobody has to know its letters again.
            let command = said(command, false);
            format!("This hook also runs bark, and is left alone: {command}\n")
        })
        .collect())
}

fn server(file: &Path, program: &str) -> Result<Server> {
    let odd = || format!("{} is not as expected, so nothing changed", path(file));
    let all = read(file)?.unwrap_or_default();
    let servers = match all.get("mcpServers") {
        None => return Ok(Server::Missing),
        Some(servers) => servers.as_object().ok_or_else(odd)?,
    };
    let Some(server) = servers.get("bark") else {
        return Ok(Server::Missing);
    };
    match server["command"].as_str() {
        Some(command) if is_bark(command) && server["args"] == json!(["mcp"]) => {
            Ok(if command == program {
                Server::Current
            } else {
                let env = server["env"].as_object();
                Server::Old {
                    env: env.is_some_and(|env| !env.is_empty()),
                }
            })
        }
        _ => Err(format!(
            "{} has another server with the name bark, so nothing changed",
            path(file)
        )
        .into()),
    }
}

fn read(file: &Path) -> Result<Option<Object>> {
    let text = match fs::read(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound && !file.is_symlink() => {
            return Ok(None);
        }
        text => text.map_err(|error| format!("{}: {error}", path(file)))?,
    };
    // Only the place: what the parser says about a wrong value repeats that value. And no place where the
    // parser has none, as for a file that is empty or that is a list as a whole.
    let object = serde_json::from_slice(&text).map_err(|error| {
        let place = match error.column() {
            0 => String::new(),
            column => format!(", at line {}, column {column}", error.line()),
        };
        format!(
            "{} is left alone: it is not the JSON that Claude Code keeps there{place}",
            path(file)
        )
    })?;
    Ok(Some(object))
}

/// The settings with exactly these hooks of bark, or nothing if that is what they have.
fn changed(file: &Path, wanted: &[(&str, Value)]) -> Result<Option<Changed>> {
    let odd = || {
        format!(
            "{} is left alone: its hooks are not as expected",
            path(file)
        )
    };
    let mut settings = read(file)?.unwrap_or_default();
    let empty = || Value::Object(Map::new());
    let events = settings.entry("hooks").or_insert_with(empty);
    let events = events.as_object_mut().ok_or_else(odd)?;
    let (mut had, mut same) = (false, true);
    for event in EVENTS {
        let wanted = wanted.iter().find(|(its, _)| *its == event);
        let wanted = wanted.map(|(_, group)| group);
        let groups = events.entry(event).or_insert_with(|| json!([]));
        let groups = groups.as_array_mut().ok_or_else(odd)?;
        let mut own = Vec::new();
        for group in groups.iter() {
            let hooks = group.get("hooks").and_then(Value::as_array);
            if hooks.ok_or_else(odd)?.iter().any(is_own) {
                own.push(group);
            }
        }
        had |= !own.is_empty();
        if !own.into_iter().eq(wanted) {
            same = false;
            groups.retain_mut(|group| {
                let Some(hooks) = group["hooks"].as_array_mut() else {
                    return true;
                };
                let before = hooks.len();
                hooks.retain(|hook| !is_own(hook));
                // Not a group that was empty before.
                !hooks.is_empty() || before == 0
            });
            groups.extend(wanted.cloned());
        }
        if groups.is_empty() {
            events.shift_remove(event);
        }
    }
    if events.is_empty() {
        settings.shift_remove("hooks");
    }
    Ok((!same).then_some(Changed { settings, had }))
}

struct Changed {
    settings: Object,
    /// Whether some hooks of bark were there.
    had: bool,
}

/// Reads the file again, because `claude` ran since.
fn write(file: &Path, wanted: &[(&str, Value)]) -> Result<()> {
    let Some(Changed { settings, had }) = changed(file, wanted)? else {
        return Ok(());
    };
    let (target, mode) = match fs::canonicalize(file) {
        Ok(target) => {
            // Only once, so that it stays the one from before.
            let copy = file.with_file_name("settings.json.before-bark");
            if !had && !copy.exists() {
                fs::copy(&target, &copy)
                    .map_err(|error| format!("cannot write {}: {error}", path(&copy)))?;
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
    // Sessions read it at any time, so it is never there in part.
    let new = target.with_file_name("settings.json.bark-new");
    let mut text = serde_json::to_string_pretty(&settings)?;
    text.push('\n');
    let mut written = File::create(&new)?;
    written.set_permissions(mode)?;
    written.write_all(text.as_bytes())?;
    written.sync_all()?;
    fs::rename(new, target)?;
    Ok(())
}

fn claude(args: &[&str]) -> Result<()> {
    let ran = Command::new("claude")
        .args(args)
        .stdin(Stdio::null())
        .output();
    let ran = ran.map_err(|error| format!("`claude` does not start: {error}"))?;
    if ran.status.success() {
        return Ok(());
    }
    // Claude Code repeats what its files say, so it is led in and moved in. It may say why on either output.
    let said = [&ran.stderr, &ran.stdout].map(|it| shown::moved_in(&String::from_utf8_lossy(it)));
    let [errors, printed] = said;
    let said = if errors.is_empty() { printed } else { errors };
    let asked = shown::command(args);
    Err(if said.is_empty() {
        format!("`claude {asked}` failed, and Claude Code said nothing about it.")
    } else {
        format!("`claude {asked}` failed. Claude Code said:{said}")
    }
    .into())
}

#[tokio::main(flavor = "current_thread")]
async fn can_wake(settings: &Path, program: &str) -> Result<()> {
    let all = read(settings)?.unwrap_or_default();
    if is_off(&all) {
        return Err(format!(
            "bark is in Claude Code, but no session can be woken: {} has `disableAllHooks`",
            path(settings)
        )
        .into());
    }
    // The reason names folders, and has what the node wrote when it did not start, which names more of them.
    let why = |what: &str, error: &dyn Error| {
        let why = shown::moved_in(&error.to_string());
        format!("bark is in Claude Code, but no session can be woken, because {what}:{why}")
    };
    let folders = Folders::locate(|name| std::env::var_os(name))
        .map_err(|error| why("bark does not find its folders", &error))?;
    let node = Client::connect_or_start(&folders, Path::new(program), PATIENCE).await;
    node.map_err(|error| why("the node does not run", &error))?;
    Ok(())
}

fn say(text: &str) -> Result<ExitCode> {
    io::stdout().write_all(text.as_bytes())?;
    Ok(ExitCode::SUCCESS)
}
