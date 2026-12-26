//! Puts bark into Claude Code, and takes it out again: a server, which `claude mcp` keeps, and hooks
//! in its settings. Both files belong to somebody else, so whatever is odd stops it.

use std::error::Error;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use bark_client::shown::{self, path, said, visible};
use bark_client::{
    Client, Folders, NOT_INSTALLED, NOTHING_TO_DO, NotRead, STATE_READS, Unanswered, ask,
    is_version, on_path, read_file, same_program, state_fits,
};
use serde_json::{Map, Value, json};

use crate::PATIENCE;

/// In seconds, 7 days. Claude Code ends a hook after that.
const WAIT: u32 = 604_800;
/// How long Claude Code may need to say its version, for `state`: its one question. A change that takes
/// `state` over its time does not build. What is left of that time is for reading the two files.
const AGENT: Duration = Duration::from_secs(5);
const _: () = assert!(state_fits(&[AGENT]));
/// More than Claude Code ever keeps in one of its files. A longer one is not read, not even its start.
const LONGEST: u64 = 64 * 1024 * 1024;
/// What `state` says of a file that is longer than it reads.
const TOO_LONG: &str = "not looked at, the file is too long";

const ADD: [&str; 6] = ["mcp", "add", "--scope", "user", "bark", "--"];
const REMOVE: [&str; 5] = ["mcp", "remove", "--scope", "user", "bark"];

/// With it, somebody gives Claude Code another folder than `~/.claude`.
const OWN_FOLDER: &str = "CLAUDE_CONFIG_DIR";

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
    /// It starts another bark, which was installed somewhere else.
    Old {
        command: String,
        /// What somebody set for it, by name. `claude mcp add` writes a new entry, without any of it.
        own: Vec<String>,
    },
    Current,
    /// Not bark's: another program, or bark with other arguments.
    Other,
}

/// How bark stands in Claude Code. Both files are read before anything changes.
struct Stands<'a> {
    program: &'a str,
    servers: PathBuf,
    settings: PathBuf,
    server: Server,
    /// Those that bark wants there.
    hooks: Vec<(&'static str, Value)>,
    /// Whether the settings have exactly those.
    same: bool,
}

fn stands(change: Change, program: &Path) -> Result<Stands<'_>> {
    let (servers, settings) = files()?;
    let program = program.to_str().ok_or("the path of bark is not UTF-8")?;
    if !is_bark(program) {
        // It would not know its own entries again.
        let program = said(program, true);
        return Err(format!("{program} must have the name `bark`, so nothing changed").into());
    }
    // By the text: `setup` writes the path that it was given, and says so when another one is there.
    let server = server(&servers, program)?;
    if server == Server::Other && change != Change::Remove {
        return Err(format!(
            "{} has another server with the name bark, so nothing changed",
            path(&servers)
        )
        .into());
    }
    let hooks = match change {
        Change::Remove => Vec::new(),
        _ => hooks(program),
    };
    let same = changed(&settings, &hooks)?.is_none();
    Ok(Stands {
        program,
        servers,
        settings,
        server,
        hooks,
        same,
    })
}

pub fn setup(change: Change, program: &Path) -> Result<ExitCode> {
    // Looked for once, and then started by this path.
    let claude = on_path("claude", std::env::var_os("PATH").as_deref());
    let stands = stands(change, program);
    // Claude Code keeps the server, so `claude` is needed where the server has to change, and only there:
    // somebody may reach theirs in a way that this does not see, and still gets new hooks. Asked what it would
    // do where it is needed and not found, there is one thing to say, whatever else is wrong. That is no fault,
    // and it comes before all else.
    let needs_none = matches!(
        stands,
        Ok(Stands {
            server: Server::Current,
            ..
        })
    );
    if change == Change::Show && claude.is_none() && !needs_none {
        // Not "is not installed": somebody may reach theirs in another way, and then `--write` fails as well.
        let absent = say("bark finds no Claude Code: `claude` is not on the PATH.\n");
        return absent.map(|_| NOT_INSTALLED.into());
    }
    let Stands {
        program,
        servers,
        settings,
        server,
        hooks,
        same,
    } = stands?;
    // `--remove` takes out only what is bark's.
    let is_out = |server: &Server| matches!(server, Server::Missing | Server::Other);
    let done = same
        && match change {
            Change::Remove => is_out(&server),
            _ => server == Server::Current,
        };
    // Also when it only shows: nobody shall say yes to what `--write` then refuses.
    if let (true, Server::Old { command, own }) = (change != Change::Remove, &server)
        && !own.is_empty()
    {
        let names = own.iter().map(|name| format!("`{}`", said(name, false)));
        let names = names.collect::<Vec<_>>().join(", ");
        let changed = match change {
            Change::Write => ", so nothing changed",
            _ => "",
        };
        return Err(format!(
            "the server `bark` in {} starts {}, and it is left alone{changed}: somebody set {names} for it, \
            which `claude mcp add` would drop. `bark setup claude --remove` takes it out",
            path(&servers),
            said(command, true),
        )
        .into());
    }
    // What stays of somebody else, that has bark's name or runs bark.
    let mut others = similar(&settings)?;
    let named = || {
        let file = path(&servers);
        format!(
            "The server `bark` in {file} is not bark's and stays: take it out by hand if it shall go.\n"
        )
    };
    if server == Server::Other {
        others.insert_str(0, &named());
    }
    let say = |text: &str| say(&format!("{text}{others}"));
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
            // Only what is missing.
            let hooks = (!same).then_some((settings.as_path(), &hooks[..]));
            say(&(plan(&servers, &server, hooks, program) + &off.unwrap_or_default()))
        }
        // Nothing of bark is there, and no Claude Code. bark asks every part, and is told so with a number. Not
        // where there is something to say: bark keeps quiet about the others.
        (Change::Remove, true) if claude.is_none() && others.is_empty() => {
            say("bark is not in Claude Code, and `claude` is not on the PATH.\n")
                .map(|_| NOT_INSTALLED.into())
        }
        (Change::Remove, true) => say("bark is not in Claude Code.\n"),
        (Change::Remove, false) => {
            // First what needs no Claude Code: whoever took that away must still get rid of the hooks.
            write(&settings, &hooks)?;
            let mut said =
                "bark is no longer in Claude Code. Sessions that are open now keep it until they end.\n"
                    .to_owned();
            if !is_out(&server) {
                // Half of it is done by now, and whoever reads why the rest failed must know that.
                let half = format!("bark has no hooks in {} now", path(&settings));
                let file = path(&servers);
                // Nobody hears of the others in another way.
                let fault = |why: String| format!("{why}\n{others}").trim_end().to_owned();
                let claude = claude.ok_or_else(|| {
                    fault(format!(
                        "{half}, but its server is still in {file}: bark finds no Claude Code to take it \
                        out, `claude` is not on the PATH"
                    ))
                })?;
                let ran = run(&claude, &REMOVE);
                // Whether the server is out is read from the file, whatever `claude` said.
                let still = match self::server(&servers, program) {
                    Ok(Server::Missing) => None,
                    // Somebody was faster.
                    Ok(Server::Other) => {
                        said.push_str(&named());
                        None
                    }
                    Ok(_) => Some(format!("{half}, but its server is still in {file}")),
                    Err(why) => Some(format!(
                        "{half}, and bark cannot tell whether its server is still there: {}",
                        bare(why.as_ref())
                    )),
                };
                if let Some(still) = still {
                    return Err(fault(format!("{still}. {}", word(ran, &REMOVE))).into());
                }
            }
            say(&said)
        }
        (Change::Write, _) => {
            let replaced = match &server {
                Server::Old { command, .. } => Some(said(command, true)),
                _ => None,
            };
            if server == Server::Current {
                write(&settings, &hooks)?;
            } else {
                let claude = claude.ok_or(
                    "bark finds no Claude Code to add its server to: `claude` is not on the PATH, so \
                    nothing changed",
                )?;
                // Only tried before the server changes: what cannot be written is found while nothing has
                // changed yet. They are written after it, from what they hold then.
                tried(&settings, &hooks)?;
                // After each run of `claude` the server is read from the file. What is there counts, and not
                // whether `claude` said that it went well.
                let mut now = Ok(server);
                let mut ran = Ok(());
                let mut asked = REMOVE.to_vec();
                if replaced.is_some() {
                    ran = run(&claude, &asked);
                    now = self::server(&servers, program);
                }
                // Not added over a server that is still there.
                let out = replaced.is_some() && matches!(now, Ok(Server::Missing));
                if matches!(now, Ok(Server::Missing)) {
                    asked = add(program);
                    ran = run(&claude, &asked);
                    now = self::server(&servers, program);
                }
                if !matches!(now, Ok(Server::Current)) {
                    let left = left(now, &servers, replaced.as_deref(), out);
                    return Err(format!("{left}. {}", word(ran, &asked)).into());
                }
                write(&settings, &hooks).map_err(|error| {
                    format!(
                        "bark's server is in {} now, but its hooks are not in {}: {error}. When that is \
                        mended, `bark setup claude --write` finishes it",
                        path(&servers),
                        path(&settings)
                    )
                })?;
            }
            can_wake(&settings, program)?;
            let first = match (done, replaced) {
                (true, _) => "bark is already in Claude Code.".to_owned(),
                (_, None) => "bark is in Claude Code now.".to_owned(),
                (_, Some(command)) => format!(
                    "bark is in Claude Code now, in place of the server that started {command}."
                ),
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
    let home = home().ok_or("HOME is not set")?;
    let folder = claude_folder().ok_or("HOME is not set")?;
    // An older name of the same file. Claude Code 2.1.358 was seen to use it whenever it is a file, also behind a
    // link and whatever it holds, and then it does not look at the other one.
    let older = folder.join(".config.json");
    let servers = if older.is_file() {
        older
    } else {
        own_folder().unwrap_or(home).join(".claude.json")
    };
    Ok((servers, folder.join("settings.json")))
}

/// Where Claude Code keeps the rest.
fn claude_folder() -> Option<PathBuf> {
    own_folder().or_else(|| Some(home()?.join(".claude")))
}

fn own_folder() -> Option<PathBuf> {
    let own = std::env::var_os(OWN_FOLDER).filter(|folder| !folder.is_empty());
    own.map(|own| whole(own.into()))
}

fn home() -> Option<PathBuf> {
    std::env::home_dir().map(whole)
}

/// A folder that is no full path is meant from where somebody stands. In full, it is the same one for a `claude`
/// that is started elsewhere.
fn whole(folder: PathBuf) -> PathBuf {
    std::path::absolute(&folder).unwrap_or(folder)
}

/// Starts the `claude` that was found, from the root. It may be a script that finds another program on the PATH,
/// such as `node`, and a part of the PATH that is no full path leads to the folder where somebody stands: that may
/// be the repository of somebody else.
fn started(claude: &Path) -> Command {
    let mut command = Command::new(claude);
    command.current_dir("/");
    let folders = [(OWN_FOLDER, own_folder()), ("HOME", home())];
    for (name, folder) in folders {
        if let Some(folder) = folder {
            command.env(name, folder);
        }
    }
    command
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
    // Each file is read once, and less of it than `setup` reads: a report has little time.
    let read = |file: &Path| read_at_most(file, STATE_READS).map(Option::unwrap_or_default);
    let server = read(&servers).and_then(|all| Ok(server_in(&all, &servers, &program)?));
    let server = match server {
        Ok(Server::Missing) => "missing",
        // For `setup` it is another one, by its text. But a report says how things are, and a link to this
        // bark starts it.
        Ok(Server::Old { command, .. }) if same_program(&command, &program) => {
            "starts this bark, by another path"
        }
        Ok(Server::Old { .. }) => "starts another bark than this one",
        Ok(Server::Current) => "starts this bark",
        Ok(Server::Other) => "another server has the name",
        Err(Unread::TooLong) => TOO_LONG,
        Err(Unread::Other(_)) => "not understood",
    };
    let all = read(&settings);
    let off = all.as_ref().is_ok_and(is_off);
    let hooks = all.and_then(|all| {
        // The settings may name this bark by another path, in their first hook of bark. Then they are as
        // `bark setup` makes them for that one.
        let named = all_hooks(&all).find_map(bark_of);
        let named = named.filter(|named| same_program(named, &program));
        let named = named.as_deref().unwrap_or(&program);
        let changed = with_hooks(all, &settings, &hooks(named))?;
        Ok((changed.is_none(), named == program))
    });
    let hooks = match hooks {
        Ok((true, true)) => "as `bark setup` makes them",
        Ok((true, false)) => "as `bark setup` makes them, by another path",
        Ok((false, _)) => "not as `bark setup` makes them",
        Err(Unread::TooLong) => TOO_LONG,
        Err(Unread::Other(_)) => "not understood",
    };
    lines.extend([format!("Server: {server}"), format!("Hooks: {hooks}")]);
    if off {
        lines.push("All hooks are turned off (`disableAllHooks`).".into());
    }
    lines
}

/// The version in what `claude --version` says, `2.1.7 (Claude Code)`, or why there is none. Only a line that is
/// that as a whole counts: a number somewhere in what Claude Code prints may be anything, also one on a line
/// of its own.
fn agent() -> String {
    let Some(claude) = on_path("claude", std::env::var_os("PATH").as_deref()) else {
        return "not found".into();
    };
    let said = match ask(started(&claude).arg("--version"), AGENT, 1000) {
        Ok(answer) => answer,
        // It was found, so what is missing is the program that it is written for.
        Err(Unanswered::Missing | Unanswered::Unstarted) => return "does not start".into(),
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

/// What `--write` would do, and only that: the server if it has to change, the hooks if they do.
fn plan(
    servers: &Path,
    server: &Server,
    hooks: Option<(&Path, &[(&str, Value)])>,
    program: &str,
) -> String {
    let needs = match (server != &Server::Current, hooks.is_some()) {
        (true, true) => "a server and hooks",
        (true, false) => "a server",
        _ => "hooks",
    };
    let mut plan = format!("bark needs {needs} in Claude Code. Nothing has changed yet.\n\n");
    if server != &Server::Current {
        // A line for a shell is one only as long as nothing in it had to be written out.
        let lead = if visible(program, true) == program {
            "The server:"
        } else {
            "The server, with what a terminal would not show written out, so not to be typed as it stands:"
        };
        let add = shown::command(&add(program));
        plan += &format!("{lead}\n\nclaude {add}\n\n");
    }
    if let Server::Old { command, .. } = server {
        // `claude mcp add` writes a new entry. Nobody says yes to that without knowing.
        let (file, command) = (path(servers), said(command, true));
        plan +=
            &format!("It would replace the server `bark` in {file}, which starts {command}.\n\n");
    }
    if let Some((settings, hooks)) = hooks {
        let hooks: Object = hooks
            .iter()
            .map(|(event, group)| ((*event).into(), json!([group])))
            .collect();
        // The path of bark is in it, and JSON alone writes out only some of what a terminal does not show.
        let hooks = shown::json(&format!("{:#}", json!({ "hooks": hooks })));
        plan += &format!("The hooks, in {}:\n\n{hooks}\n\n", path(settings));
    }
    // How to have it done is for bark to say: it knows by which command somebody came here, and says it once for
    // all agent programs.
    plan.truncate(plan.trim_end().len());
    plan + "\n"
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

/// Whether a program with this path is bark, wherever it is.
fn is_bark(path: &str) -> bool {
    Path::new(path)
        .file_name()
        .is_some_and(|name| name == "bark")
}

/// Whether the hook runs bark and nothing else. The user may have made a longer command of it.
fn is_own(hook: &Value) -> bool {
    bark_of(hook).is_some()
}

/// The path of bark in a hook that runs bark and nothing else.
fn bark_of(hook: &Value) -> Option<String> {
    let command = hook["command"].as_str().unwrap_or_default();
    let program = command
        .strip_suffix(" hook wait")
        .or_else(|| command.strip_suffix(" hook unread"))?;
    let inner = program
        .strip_prefix('\'')
        .and_then(|rest| rest.strip_suffix('\''));
    let path = inner.map_or_else(|| program.into(), |inner| inner.replace(r"'\''", "'"));
    (is_bark(&path) && quoted(&path) == program).then_some(path)
}

/// Every hook of the events that bark uses, whoever wrote it.
fn all_hooks(settings: &Object) -> impl Iterator<Item = &Value> {
    let events = settings.get("hooks");
    let groups = EVENTS
        .iter()
        .filter_map(move |event| events?[*event].as_array());
    let hooks = groups
        .flatten()
        .filter_map(|group| group["hooks"].as_array());
    hooks.flatten()
}

/// Names the hooks that run bark in some other way, which stay as they are.
fn similar(settings: &Path) -> Result<String> {
    let file = path(settings);
    let settings = read(settings)?.unwrap_or_default();
    let similar = all_hooks(&settings).filter(|hook| !is_own(hook));
    let commands = similar.filter_map(|hook| hook["command"].as_str());
    Ok(commands
        .filter(|command| command.contains("bark hook ") || command.contains("bark\" hook "))
        .map(|command| {
            // No path: nobody has to know its letters again.
            let command = said(command, false);
            format!("This hook in {file} also runs bark, and is left alone: {command}\n")
        })
        .collect())
}

/// `program` is the path of the bark that asks. By the text: `setup` writes the path that it was given.
fn server(file: &Path, program: &str) -> Result<Server> {
    server_in(&read(file)?.unwrap_or_default(), file, program)
}

/// The same, for what the file was read to hold.
fn server_in(all: &Object, file: &Path, program: &str) -> Result<Server> {
    let odd = || format!("{} is not as expected, so nothing changed", path(file));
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
                Server::Old {
                    command: command.into(),
                    own: own(server),
                }
            })
        }
        _ => Ok(Server::Other),
    }
}

/// What somebody set for an entry, by name. Not what `claude mcp add --scope user` writes by itself, as Claude
/// Code 2.1.358 was seen to: `type` with `stdio`, `command`, `args`, and an empty `env`.
fn own(entry: &Value) -> Vec<String> {
    let is_own = |(name, value): &(&String, &Value)| match name.as_str() {
        "command" | "args" => false,
        "type" => value.as_str() != Some("stdio"),
        "env" => value.as_object().is_none_or(|env| !env.is_empty()),
        _ => true,
    };
    let entry = entry.as_object().into_iter().flatten();
    let mut names: Vec<_> = entry.filter(is_own).map(|(name, _)| name.clone()).collect();
    // Not as the file has them.
    names.sort_unstable();
    names
}

/// What a file of Claude Code holds, or nothing where there is no such file. Only a file is read, and only as
/// far as such a file is ever long: a pipe under that name would never end, and a start of a file is not what
/// it holds.
fn read(file: &Path) -> Result<Option<Object>> {
    read_at_most(file, LONGEST).map_err(|unread| match unread {
        Unread::TooLong => {
            let file = path(file);
            format!("{file} is left alone: it is too long for a file of Claude Code").into()
        }
        Unread::Other(why) => why,
    })
}

/// Why a file of Claude Code says nothing: it is longer than was asked for, or anything else, in words for
/// `setup`.
enum Unread {
    TooLong,
    Other(Box<dyn std::error::Error>),
}

impl From<Box<dyn std::error::Error>> for Unread {
    fn from(why: Box<dyn std::error::Error>) -> Self {
        Self::Other(why)
    }
}

/// The same, of a file that has at most so many bytes.
fn read_at_most(file: &Path, most: u64) -> std::result::Result<Option<Object>, Unread> {
    let why = match read_file(file, most) {
        Ok(None) => return Ok(None),
        Ok(Some(text)) => return Ok(Some(understood(file, &text)?)),
        Err(NotRead::TooLong) => return Err(Unread::TooLong),
        Err(NotRead::NotAFile) => " is left alone: it is not a file".to_owned(),
        Err(NotRead::Failed(error)) => format!(": {error}"),
    };
    Err(Unread::Other(format!("{}{why}", path(file)).into()))
}

fn understood(file: &Path, text: &[u8]) -> Result<Object> {
    // Only the place: what the parser says about a wrong value repeats that value. And no place where the
    // parser has none, as for a file that is empty or that is a list as a whole.
    let object = serde_json::from_slice(text).map_err(|error| {
        let place = match error.column() {
            0 => String::new(),
            column => format!(", at line {}, column {column}", error.line()),
        };
        format!(
            "{} is left alone: it is not the JSON that Claude Code keeps there{place}",
            path(file)
        )
    })?;
    Ok(object)
}

/// The settings with exactly these hooks of bark, or nothing if that is what they have.
fn changed(file: &Path, wanted: &[(&str, Value)]) -> Result<Option<Changed>> {
    with_hooks(read(file)?.unwrap_or_default(), file, wanted)
}

/// The same for settings that were read from this file already.
fn with_hooks(
    mut settings: Object,
    file: &Path,
    wanted: &[(&str, Value)],
) -> Result<Option<Changed>> {
    let odd = || {
        format!(
            "{} is left alone: its hooks are not as expected",
            path(file)
        )
    };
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

/// Why something of the system's failed, with the file that it failed for.
fn cannot(what: &str, file: &Path) -> impl Fn(io::Error) -> Box<dyn Error> {
    let start = format!("cannot {what} {}", path(file));
    move |error| format!("{start}: {error}").into()
}

/// Where the settings are, behind a link if they are one, and with which mode. Asked each time that they are
/// written, and never kept: `claude` may have put another file there since.
struct Place {
    target: PathBuf,
    mode: Permissions,
    /// Whether there are settings. Where there are none, their folder is made.
    old: bool,
}

fn place(file: &Path) -> Result<Place> {
    let (target, mode, old) = match fs::canonicalize(file) {
        Ok(target) => {
            let mode = fs::metadata(&target).map_err(cannot("read", &target))?;
            (target, mode.permissions(), true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let folder = file.parent().unwrap_or(file);
            fs::create_dir_all(folder).map_err(cannot("make the folder", folder))?;
            (file.into(), Permissions::from_mode(0o600), false)
        }
        Err(error) => return Err(cannot("find", file)(error)),
    };
    Ok(Place { target, mode, old })
}

impl Place {
    /// Where the new settings are written before they are put in the place of the old ones.
    fn new_file(&self) -> PathBuf {
        self.target.with_file_name("settings.json.bark-new")
    }

    /// Where the copy from before will lie, if one is to be made: beside the settings as Claude Code names
    /// them, and only once, so that it stays the one from before. Also a link to nothing is one.
    fn copy(&self, file: &Path, had: bool) -> Option<PathBuf> {
        let copy = file.with_file_name("settings.json.before-bark");
        (self.old && !had && fs::symlink_metadata(&copy).is_err()).then_some(copy)
    }
}

/// A new file beside this one, under a name that only this run has: the name, a dot and the number of this
/// process. Never a file that is there already. So nothing is written through a link that somebody put there, and
/// two that run at once do not write each other's files.
///
/// A run that was ended while it wrote leaves its file, and a later one may have the same number: in a container
/// it is always the same small one. So where the name is taken, the next one is tried, with a number after it.
fn fresh(file: &Path) -> Result<(PathBuf, File)> {
    let name = file.file_name().unwrap_or_default();
    let mut again = 0;
    loop {
        let mut own = name.to_owned();
        own.push(format!(".{}", std::process::id()));
        if again > 0 {
            own.push(format!(".{again}"));
        }
        let new = file.with_file_name(own);
        match made(&new) {
            Ok(made) => return Ok((new, made)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && again + 1 < NAMES => {
                again += 1;
            }
            Err(error) => return Err(cannot("write", &new)(error)),
        }
    }
}

/// How many names `fresh` tries for one file.
const NAMES: usize = 8;

/// A file that was not there, for this user alone until it is filled.
fn made(new: &Path) -> io::Result<File> {
    let mut made = OpenOptions::new();
    made.write(true).create_new(true).mode(0o600).open(new)
}

/// Writes all of it into a new file, which gets this mode only when all of it is there: a file that is left in
/// part stays this user's alone.
fn filled(mut new: File, mut all: impl Read, mode: &Permissions) -> io::Result<()> {
    io::copy(&mut all, &mut new)?;
    new.set_permissions(mode.clone())?;
    new.sync_all()
}

/// Tries whether the settings can be written with exactly these hooks of bark, and leaves nothing but a folder
/// that was missing: where each new file will be, one is made and taken away again. What cannot be written fails
/// here, while nothing has changed yet. Nothing is kept for later, because others write there meanwhile: `claude`,
/// and another setup.
fn tried(file: &Path, wanted: &[(&str, Value)]) -> Result<()> {
    let Some(Changed { had, .. }) = changed(file, wanted)? else {
        return Ok(());
    };
    let place = place(file)?;
    for file in [Some(place.new_file()), place.copy(file, had)]
        .iter()
        .flatten()
    {
        let (made, _) = fresh(file)?;
        let _ = fs::remove_file(made);
    }
    Ok(())
}

/// Keeps the settings as they are before bark changes them. Written whole under a name of its own and then put
/// in place, and only if no copy is there: so a copy is never there in part, and the first one stays.
///
/// It is put in place with a second name for the same file, which some file systems do not have. There it is
/// written in its place, and taken away if that fails: a missing link never stops a setup. No test makes such a
/// link fail, which takes a file system of that kind.
fn keep(place: &Place, copy: &Path) -> Result<()> {
    let fill = |new: File| {
        File::open(&place.target).and_then(|settings| filled(new, settings, &place.mode))
    };
    // Another setup that ran at once kept them: that is no fault.
    let there = |error: &io::Error| error.kind() == io::ErrorKind::AlreadyExists;
    let (first, new) = fresh(copy)?;
    let kept = fill(new).and_then(|()| match fs::hard_link(&first, copy) {
        Err(error) if !there(&error) => match made(copy) {
            Ok(new) => fill(new).inspect_err(|_| {
                let _ = fs::remove_file(copy);
            }),
            Err(error) if there(&error) => Ok(()),
            Err(error) => Err(error),
        },
        _ => Ok(()),
    });
    let _ = fs::remove_file(&first);
    kept.map_err(cannot("write", copy))
}

/// Puts exactly these hooks of bark into the settings, if they do not have them. All of it is read here and
/// now, also where the settings are and their mode: `claude` may have run since they were looked at.
fn write(file: &Path, wanted: &[(&str, Value)]) -> Result<()> {
    let Some(Changed { settings, had }) = changed(file, wanted)? else {
        return Ok(());
    };
    let place = place(file)?;
    if let Some(copy) = place.copy(file, had) {
        keep(&place, &copy)?;
    }
    let mut text = serde_json::to_string_pretty(&settings)?;
    text.push('\n');
    // Sessions read it at any time, so it is never there in part.
    let (new, made) = fresh(&place.new_file())?;
    let written = filled(made, text.as_bytes(), &place.mode).map_err(cannot("write", &new));
    let placed = written.and_then(|()| {
        let what = format!("put {} in the place of", path(&new));
        fs::rename(&new, &place.target).map_err(cannot(&what, &place.target))
    });
    if placed.is_err() {
        let _ = fs::remove_file(&new);
    }
    placed
}

/// How the server stands after `claude` ran and bark's is not in: read from the file, so that what is done by
/// then is said with what failed. `replaced` is the command of a server that was there before, and `out` says
/// that it was taken out.
fn left(now: Result<Server>, servers: &Path, replaced: Option<&str>, out: bool) -> String {
    let file = path(servers);
    let stands = match now {
        Ok(Server::Missing) if out => "bark's is not in it".to_owned(),
        Ok(Server::Missing) => {
            return format!("bark's server is not in {file}, so nothing changed");
        }
        Ok(Server::Old { command, .. }) => {
            let command = said(&command, true);
            if !out && replaced == Some(&command) {
                return format!(
                    "the server that started {command} is still in {file}, so nothing changed"
                );
            }
            format!("one that starts {command} is there, not bark's")
        }
        Ok(Server::Current) => "bark's is in it".to_owned(),
        Ok(Server::Other) => "another server has the name bark".to_owned(),
        Err(why) => format!(
            "bark cannot tell how its server stands: {}",
            bare(why.as_ref())
        ),
    };
    match replaced {
        Some(command) if out => {
            format!("the server that started {command} is out of {file} now, and {stands}")
        }
        _ => format!("in {file}, {stands}"),
    }
}

/// Why the server could not be read, without the claim that nothing changed: `server` adds it, and it is true
/// where the file is read before anything was done, not after `claude` ran.
fn bare(why: &dyn Error) -> String {
    let why = why.to_string();
    let bare = why.strip_suffix(", so nothing changed");
    bare.map(str::to_owned).unwrap_or(why)
}

/// What `claude` said of what it was asked for, to go with how its file stands after it.
fn word(ran: Result<()>, asked: &[&str]) -> String {
    match ran {
        Err(error) => error.to_string(),
        Ok(()) => format!(
            "`claude {}` ended as if it had gone well",
            shown::command(asked)
        ),
    }
}

/// Has Claude Code do it: the file that was found for it, not whatever has its name where this runs.
fn run(claude: &Path, args: &[&str]) -> Result<()> {
    let ran = started(claude).args(args).stdin(Stdio::null()).output();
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
