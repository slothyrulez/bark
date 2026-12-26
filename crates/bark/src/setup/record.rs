//! What `bark setup` learned of each agent program when it last looked, in one small file. `bark status` reads it,
//! and says where bark is still missing.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::Write as _;
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use bark_node::Folders;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Of this form. A file with another number is of another bark, and is as none.
const VERSION: u64 = 1;

/// How bark stands in one agent program, by its word in the file.
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stands {
    In,
    /// The agent program is there, and bark is not in it.
    NotIn,
    /// The agent program is not on this computer.
    NotFound,
    /// Somebody took bark out of it.
    NotWanted,
}

/// What the file holds of this agent program. A file that is missing, broken or of another bark holds nothing, and
/// neither does a word that this bark does not know. It is only what was true when somebody last looked.
pub fn kept(word: &str) -> Option<Stands> {
    Stands::deserialize(agents(&file().ok()?).get(word)?).ok()
}

/// What a look found. It never takes away that bark is in: the look may be from a shell that does not find the agent
/// program, and a plan may only renew something. And where somebody took bark out, one that still finds it missing
/// changes nothing: they know, and `bark status` is not to remind them.
pub fn looked(word: &str, stands: Stands) {
    if stands == Stands::In || !matches!(kept(word), Some(Stands::In | Stands::NotWanted)) {
        set(word, stands);
    }
}

/// What a look found after a `--write` that failed. As any look, it does not take away that bark is in: it may have
/// changed nothing, and an older bark is still there. But whoever had it added wants it, also after taking it out.
pub fn failed(word: &str, stands: Stands) {
    if stands == Stands::In || kept(word) != Some(Stands::In) {
        set(word, stands);
    }
}

/// Neither bark nor the agent program is there: a part said so that was asked to take bark out. Unlike a look, it
/// knows that bark is not in. But nobody named it, so nobody said that they do not want bark there.
pub fn absent(word: &str) {
    if kept(word) != Some(Stands::NotWanted) {
        set(word, Stands::NotFound);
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
    agents.insert(word.to_owned(), json!(stands));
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
