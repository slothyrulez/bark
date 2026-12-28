//! Where Hermes keeps what its user set, and what its own commands say of that and change there. They keep the comments in the
//! file and whatever else is in it, so bark neither reads nor writes it itself.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use bark_client::setup::{NOTHING, key, keys};
use bark_client::{is_version, on_path, read_file, same_file, shown};
use serde_json::Value;

/// Names the folder, for `hermes` and for whatever it starts. bark's plugin hands on the one that it lies in.
const PLACE: &str = "HERMES_HOME";
/// Whether Hermes takes lines from bark's plugin, which then start a turn.
pub const LINES: &str = "plugins.entries.bark.allow_gateway_injection";

/// The folder of the Hermes that this user has now, found as `hermes` does it: a profile has one of its own.
pub fn folder() -> Result<PathBuf, String> {
    let root = match named(PLACE)? {
        Some(root) => root,
        None => named("HOME")?.ok_or("HOME is not set")?.join(".hermes"),
    };
    let is_of_a_profile = |folder: &Path| {
        let above = folder.parent().and_then(Path::file_name);
        above.is_some_and(|name| name == "profiles")
    };
    if is_of_a_profile(&root) {
        return Ok(root);
    }
    let file = root.join("active_profile");
    // Hermes passes over one that it cannot read.
    let text = read_file(&file, 4096).ok().flatten();
    let text = text.and_then(|text| String::from_utf8(text).ok());
    let text = text.unwrap_or_default();
    let name = text.trim_start_matches('\u{feff}').trim();
    if name.is_empty() || name == "default" {
        return Ok(root);
    }
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-".contains(c);
    let folder = root.join("profiles").join(name);
    if !name.chars().all(plain) || !folder.is_dir() {
        return Err(format!(
            "{} names a profile that is not there{NOTHING}: `hermes profile use default` goes back to the usual one",
            shown::path(&file)
        ));
    }
    Ok(folder)
}

/// The one of the Hermes that started this, whichever profile is chosen now.
pub fn folder_of_the_session() -> Result<PathBuf, String> {
    match named(PLACE)? {
        Some(folder) => Ok(folder),
        None => folder(),
    }
}

fn named(name: &str) -> Result<Option<PathBuf>, String> {
    let path = std::env::var_os(name).filter(|path: &OsString| !path.is_empty());
    match path.map(PathBuf::from) {
        Some(path) if !path.is_absolute() => Err(format!("{name} is not a full path{NOTHING}")),
        path => Ok(path),
    }
}

/// The file with the settings.
pub fn settings(folder: &Path) -> PathBuf {
    folder.join("config.yaml")
}

/// The `hermes` that is started, with its full path.
pub fn found() -> Option<PathBuf> {
    on_path("hermes", std::env::var_os("PATH").as_deref())
}

/// The version in what `hermes --version` prints: `Hermes Agent v1.0.8+2146.g73cd2be (2026.9.24) · …`. Only a line that begins
/// so counts, as a number somewhere may be anything.
pub fn version<'a>(mut said: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    said.find_map(|line| {
        let version = line.strip_prefix("Hermes Agent v")?;
        let version = version.split([' ', '+']).next()?;
        is_version(version).then_some(version)
    })
}

/// Hermes's own commands, for one folder.
pub struct Hermes {
    pub program: PathBuf,
    pub folder: PathBuf,
}

impl Hermes {
    /// However it ended. It gets no input: to its questions it takes what it proposes then, which is a yes.
    fn ran(&self, args: &[&str]) -> Result<Output, Failed> {
        let mut hermes = Command::new(&self.program);
        hermes.args(args).env(PLACE, &self.folder);
        // From a folder that is no project.
        hermes.current_dir("/").stdin(Stdio::null());
        let ran = hermes.output();
        ran.map_err(|error| format!("`hermes` does not start: {error}").into())
    }

    /// Has it do that, and gives what it printed. That it ends well does not say that it did it.
    pub fn does(&self, args: &[&str]) -> Result<String, Failed> {
        said(args, &self.ran(args)?)
    }

    fn json(&self, args: &[&str]) -> Result<Value, Failed> {
        json(args, &self.does(args)?)
    }

    /// The entry `bark` among the servers.
    fn server(&self) -> Result<Option<Server>, Failed> {
        let args = ["config", "get", "mcp_servers.bark", "--json"];
        let ran = self.ran(&args)?;
        let aside = String::from_utf8_lossy(&ran.stderr);
        // Measured with Hermes 1.0.8. With other words this is a failure like any other: setup says them and changes nothing.
        let is_none = aside.lines().next_back() == Some("Config key not set: mcp_servers.bark");
        if !ran.status.success() && is_none {
            return Ok(None);
        }
        Ok(Some(Server::of(&json(&args, &said(&args, &ran)?)?)))
    }

    pub fn version(&self) -> Result<String, Failed> {
        let said = self.does(&["--version"])?;
        let version = version(said.lines())
            .ok_or_else(|| "`hermes --version` names no version".to_owned())?;
        Ok(version.into())
    }

    /// Changes nothing in the settings. But each of these commands may first finish an update of Hermes, so the first runs alone.
    pub fn settings(&self) -> Result<Settings, Failed> {
        // With a file that it cannot read, all others answer as if there were none.
        self.does(&["config", "check"])?;
        // Side by side, because each takes half a second, and bark waits only ten for a plan.
        let (path, server, plugins) = std::thread::scope(|all| {
            let path = all.spawn(|| self.does(&["config", "path"]));
            let server = all.spawn(|| self.server());
            let plugins = self.json(&["config", "get", "plugins", "--json"]);
            let gone = || Failed::from("this program could not ask Hermes".to_owned());
            (
                path.join().unwrap_or_else(|_| Err(gone())),
                server.join().unwrap_or_else(|_| Err(gone())),
                plugins,
            )
        });

        // It can be told of another file in other ways than by the variable.
        let (path, file) = (path?, settings(&self.folder));
        let path = Path::new(path.trim_end());
        let is_there = |path: &Path| {
            let is_same = path.parent().is_some_and(|it| same_file(it, &self.folder));
            is_same && path.file_name() == file.file_name()
        };
        if path != file && !is_there(path) {
            return Err(format!(
                "Hermes keeps its settings in another file than {}, and bark does not know that way",
                shown::path(&file)
            )
            .into());
        }
        let (server, plugins) = (server?, plugins?);
        let has = |list: &str| {
            let list = plugins[list].as_array();
            list.is_some_and(|names| names.iter().any(|name| name == "bark"))
        };
        Ok(Settings {
            server,
            is_enabled: has("enabled"),
            is_disabled: has("disabled"),
            takes_lines: plugins["entries"]["bark"]["allow_gateway_injection"].as_bool(),
        })
    }
}

/// What went wrong, and what Hermes said of it. That comes last: it has lines of its own, and nothing after them may look like
/// its words.
pub struct Failed {
    pub what: String,
    /// Led in, or nothing.
    pub said: String,
}

impl Failed {
    /// With what that means for its user, which comes before the words of Hermes.
    pub fn and(self, then: &str) -> String {
        format!("{}{then}{}", self.what, self.said)
    }
}

impl From<String> for Failed {
    fn from(what: String) -> Self {
        let said = String::new();
        Self { what, said }
    }
}

fn said(args: &[&str], ran: &Output) -> Result<String, Failed> {
    if ran.status.success() {
        return Ok(String::from_utf8_lossy(&ran.stdout).into_owned());
    }
    // It repeats what its files say, so it is moved in.
    let said = shown::moved_in(&String::from_utf8_lossy(&ran.stderr));
    Err(Failed {
        what: format!("`hermes {}` failed", shown::command(args)),
        said: format!(". Hermes said:{said}"),
    })
}

fn json(args: &[&str], said: &str) -> Result<Value, Failed> {
    // Not what it found: there may be a key in it.
    serde_json::from_str(said.trim()).map_err(|_| {
        let asked = shown::command(args);
        format!("`hermes {asked}` said something else than expected").into()
    })
}

/// What matters here of the settings, with what Hermes takes where they say nothing.
pub struct Settings {
    /// The entry `bark` among the servers.
    pub server: Option<Server>,
    /// Whether they name a plugin `bark` among those to load, and among those not to load. The second one counts.
    pub is_enabled: bool,
    pub is_disabled: bool,
    pub takes_lines: Option<bool>,
}

pub enum Server {
    Barks(Entry),
    Foreign,
}

pub struct Entry {
    pub command: String,
    pub is_off: bool,
    /// What else somebody set for it, which would be gone with it.
    pub more: Vec<String>,
}

impl Server {
    fn of(entry: &Value) -> Self {
        let command = entry["command"].as_str().unwrap_or_default();
        let is_bark = Path::new(command)
            .file_name()
            .is_some_and(|name| name == "bark");
        if !is_bark || entry["args"] != serde_json::json!(["mcp"]) {
            return Self::Foreign;
        }
        let all = entry.as_object().into_iter().flatten();
        let more = all.filter(|(name, _)| !["command", "args", "enabled"].contains(&name.as_str()));
        Self::Barks(Entry {
            command: command.into(),
            is_off: entry.get("enabled").is_some_and(|it| it != true),
            more: more.map(|(name, _)| name.clone()).collect(),
        })
    }
}

impl Entry {
    /// The keys, never what they hold.
    pub fn more(&self) -> Option<String> {
        let said: Vec<_> = self.more.iter().map(|name| key(name)).collect();
        keys(&said)
    }

    /// Whether it says which tools an agent may use, and how.
    pub fn has_rules(&self) -> bool {
        self.more
            .iter()
            .any(|name| name == "trust" || name == "tools")
    }
}
