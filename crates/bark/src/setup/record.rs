//! What `bark setup` learned of each agent program when it last looked, in one small file. `bark status` reads it,
//! and says where bark is still missing.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use bark_node::Folders;
use serde_json::{Map, Value, json};

use crate::agents::AGENTS;

/// Of this form. A file with another number is of another bark, and is as none.
const VERSION: u64 = 1;

/// How bark stands in one agent program.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    In,
    /// The agent program is there, and bark is not in it.
    NotIn,
    /// The agent program is not on this computer.
    NotFound,
    /// Somebody took bark out of it.
    NotWanted,
}

const WORDS: [(Stands, &str); 4] = [
    (Stands::In, "in"),
    (Stands::NotIn, "not_in"),
    (Stands::NotFound, "not_found"),
    (Stands::NotWanted, "not_wanted"),
];

/// By bark's word for each agent program. One that setup never learned anything of has none.
pub struct Record(BTreeMap<&'static str, Stands>);

impl Record {
    /// What the file holds. Missing, broken, of another bark, or with a word that this bark does not know: so
    /// much of it is as if it were not there. It is only what was true when somebody last looked.
    pub fn read() -> Self {
        let agents = file().map(|file| agents(&file)).unwrap_or_default();
        let known = AGENTS.iter().filter_map(|agent| {
            let said = agents.get(agent.word)?.as_str()?;
            let stands = WORDS.iter().find(|(_, word)| *word == said)?.0;
            Some((agent.word, stands))
        });
        Self(known.collect())
    }

    pub fn of(&self, word: &str) -> Option<Stands> {
        self.0.get(word).copied()
    }
}

/// What a look found. It never takes away that bark is in: the look may be from a shell that does not find the agent
/// program, and a plan may only renew something. And where somebody took bark out, one that still finds it missing
/// changes nothing: they know, and `bark status` is not to remind them.
pub fn looked(word: &str, stands: Stands) {
    let was = Record::read().of(word);
    if stands == Stands::In || !matches!(was, Some(Stands::In | Stands::NotWanted)) {
        set(word, stands);
    }
}

/// How it stands after a change that somebody asked for. Kept at once: whoever stops setup after it has still made
/// this change. And only this one word: another setup may have written the others since. Two that write in the same
/// moment can still lose one, and what is lost then is a hint. Where it cannot be written, setup says so once and
/// ends as it would have: the file is a help for `bark status`, no more.
pub fn set(word: &str, stands: Stands) {
    static TOLD: AtomicBool = AtomicBool::new(false);
    let kept = file().and_then(|file| {
        let cannot = |error: std::io::Error| {
            let file = bark_node::shown::path(&file);
            format!("cannot keep in {file} what setup found: {error}")
        };
        write(&file, word, stands).map_err(cannot)
    });
    if let Err(why) = kept
        && !TOLD.swap(true, Ordering::Relaxed)
    {
        super::fault(&format!("bark: {why}"));
    }
}

/// The words of the file, as they are. None if it is of another form.
fn agents(file: &Path) -> Map<String, Value> {
    let read = || {
        let all: Value = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
        let agents = all.get("agents")?.as_object()?;
        (all.get("version")?.as_u64()? == VERSION).then(|| agents.clone())
    };
    read().unwrap_or_default()
}

/// Writes the file whole: a new one for this user only, then by its name in the place of the old one.
fn write(file: &Path, word: &str, stands: Stands) -> std::io::Result<()> {
    let mut agents = agents(file);
    for (it, said) in WORDS {
        if it == stands {
            agents.insert(word.to_owned(), json!(said));
        }
    }
    let text = json!({"version": VERSION, "agents": agents}).to_string() + "\n";
    if let Some(folder) = file.parent() {
        // The node makes it so too, when it starts first.
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let new = file.with_extension(format!("json.{}", std::process::id()));
    let mut options = OpenOptions::new();
    let written = options.write(true).create_new(true).mode(0o600).open(&new);
    let written = written
        .and_then(|mut new| new.write_all(text.as_bytes()))
        .and_then(|()| fs::rename(&new, file));
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

fn file() -> Result<PathBuf, String> {
    let folders = Folders::locate(|name| std::env::var_os(name));
    let folders = folders.map_err(|why| format!("cannot keep what setup found: {why}"))?;
    Ok(folders.data.join("agents.json"))
}
