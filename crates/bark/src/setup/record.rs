//! What `bark setup` learned of each agent program when it last looked, in one small file. `bark status` reads it,
//! and says where bark is still missing.

use std::collections::BTreeMap;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};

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
#[derive(Default)]
pub struct Record(BTreeMap<&'static str, Stands>);

impl Record {
    /// What the file holds. Missing, broken, of another bark, or with a word that this bark does not know: so
    /// much of it is as if it were not there. It is only what was true when somebody last looked.
    pub fn read() -> Self {
        let read = || {
            let text = fs::read_to_string(file().ok()?).ok()?;
            let all: Value = serde_json::from_str(&text).ok()?;
            let agents = all.get("agents")?.as_object()?;
            (all.get("version")?.as_u64()? == VERSION).then(|| agents.clone())
        };
        let agents = read().unwrap_or_default();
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

    /// What a look found. Where somebody took bark out, a look that still finds it missing changes nothing: they
    /// know, and `bark status` is not to remind them.
    pub fn looked(&mut self, word: &str, stands: Stands) {
        if self.of(word) != Some(Stands::NotWanted) || stands == Stands::In {
            self.set(word, stands);
        }
    }

    /// How it stands after a change that somebody asked for.
    pub fn set(&mut self, word: &str, stands: Stands) {
        if let Some(agent) = AGENTS.iter().find(|agent| agent.word == word) {
            self.0.insert(agent.word, stands);
        }
    }

    /// Writes the file whole: a new one for this user only, then by its name in the place of the old one. Where
    /// that fails it says so, and setup ends as it would have: the file is a help for `bark status`, no more.
    pub fn keep(&self) {
        let kept = file().and_then(|file| {
            let cannot = |error: std::io::Error| {
                let file = bark_node::shown::path(&file);
                format!("cannot keep in {file} what setup found: {error}")
            };
            self.write(&file).map_err(cannot)
        });
        if let Err(why) = kept {
            eprintln!("bark: {why}");
        }
    }

    fn write(&self, file: &Path) -> std::io::Result<()> {
        let known = AGENTS.iter().filter_map(|agent| {
            let stands = self.of(agent.word)?;
            let word = WORDS.iter().find(|(it, _)| *it == stands)?.1;
            Some((agent.word.to_owned(), json!(word)))
        });
        let agents: Map<_, _> = known.collect();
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
}

fn file() -> Result<PathBuf, String> {
    let folders = Folders::locate(|name| std::env::var_os(name));
    let folders = folders.map_err(|why| format!("cannot keep what setup found: {why}"))?;
    Ok(folders.data.join("agents.json"))
}
