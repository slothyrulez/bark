//! Whether pi loads bark's file. pi passes over it when somebody turned it off, or when something else lies in that
//! folder. pi says that only by loading all that it finds, which would run the files of everybody else, and not before
//! the file is there. So these are the rules of pi 1.11.0, as far as they are needed for one file: where bark cannot
//! say for sure that pi loads it, it counts as not loaded.

use std::path::{Path, PathBuf};

use bark_client::setup::{AGAIN, Blocker};
use bark_client::{read_file, shown};
use serde_json::{Map, Value};

/// The file, as the lists in pi's settings name it.
const NAMED: &str = "extensions/bark.js";
const NAME: &str = "bark.js";
/// The lists of what pi passes over, in the order in which it reads them. They count as one.
const LISTS: [&str; 3] = [".gitignore", ".ignore", ".fdignore"];

pub enum Loads {
    Yes,
    /// Its user turned it off in this file.
    Off(PathBuf),
    /// Something is in the way, or may be. With how a report says that, which names no file.
    Not(Blocker, &'static str),
}

/// For this file of bark, whether it is there yet or not, with at most so many bytes of each of the others.
pub fn loads(script: &Path, most: u64) -> Loads {
    let (Some(folder), Some(place)) = (script.parent(), script.ancestors().nth(2)) else {
        return Loads::Yes;
    };
    let settings = by_settings(&place.join("settings.json"), script, most);
    match settings {
        Loads::Yes => by_folder(folder, most),
        settings => settings,
    }
}

fn not(file: &Path, what: &str, then: &str, state: &'static str) -> Loads {
    let what = format!("{} {what}", shown::path(file));
    let then = format!("{then}{AGAIN}");
    Loads::Not(Blocker { what, then }, state)
}

fn not_understood(file: &Path, state: &'static str) -> Loads {
    let what =
        "is not the JSON that pi reads there, and bark cannot tell whether pi loads its file";
    not(file, what, "put that right", state)
}

/// What the settings turn off. pi goes by all entries that start with `!`, then by those with `+`, then by those
/// with `-`. The others name more files, but one with `*` or `?` leaves out what the others name and it does not fit.
fn by_settings(settings: &Path, script: &Path, most: u64) -> Loads {
    let odd = || not_understood(settings, ", and the settings may turn it off");
    let Ok(all) = object(settings, most) else {
        return odd();
    };
    let list = match all.get("extensions") {
        None | Some(Value::Null) => return Loads::Yes,
        Some(Value::Array(list)) => list,
        Some(_) => return odd(),
    };
    let Some(list) = list.iter().map(Value::as_str).collect::<Option<Vec<_>>>() else {
        return odd();
    };
    let with = |sign: char| {
        list.iter()
            .filter_map(move |entry| entry.strip_prefix(sign))
    };
    let mut found: Vec<_> = with('-').map(|path| names(path, script)).collect();
    if !with('+').any(|path| names(path, script) == Some(true)) {
        found.extend(with('!').map(|pattern| matches(pattern, script)));
        let is_filter =
            |entry: &&str| !entry.starts_with(['!', '+', '-']) && entry.contains(['*', '?']);
        found.extend(list.iter().filter(|entry| is_filter(entry)).map(|_| None));
    }
    if found.contains(&Some(true)) {
        return Loads::Off(settings.into());
    }
    if found.contains(&None) {
        return not(
            settings,
            "has a pattern in `extensions` that may leave bark's file out",
            &format!("add `+{NAMED}` to that list, or take the pattern out if it starts with `-`"),
            ", and the settings may turn it off",
        );
    }
    Loads::Yes
}

/// Whether this path, which pi compares sign by sign, is that of the file. `None` when it may be the same one in
/// other words.
fn names(path: &str, script: &Path) -> Option<bool> {
    let path = path.strip_prefix("./").unwrap_or(path);
    let full = match path.strip_prefix("~/") {
        Some(rest) => Path::new(&std::env::var_os("HOME").unwrap_or_default()).join(rest),
        None => path.into(),
    };
    if path == NAMED || full.as_os_str() == script.as_os_str() {
        return Some(true);
    }
    let is_full = full.is_absolute() || path.starts_with("file:");
    (!(is_full && path.ends_with(NAME))).then_some(false)
}

/// The same for a pattern. bark knows only those that stand for themselves.
fn matches(pattern: &str, script: &Path) -> Option<bool> {
    if !is_plain(pattern) {
        return None;
    }
    if pattern == NAME {
        return Some(true);
    }
    names(pattern, script)
}

/// Whether it has no sign with a meaning of its own, in any of the languages for patterns here.
fn is_plain(pattern: &str) -> bool {
    let plain = |c: char| c.is_alphanumeric() || "._-:@ /".contains(c);
    let parts = pattern.strip_prefix('/').unwrap_or(pattern);
    pattern.chars().all(plain)
        && parts
            .split('/')
            .all(|part| !["", ".", ".."].contains(&part))
}

/// What lies in the folder beside the file.
fn by_folder(folder: &Path, most: u64) -> Loads {
    // With files named here, pi looks for nothing else.
    let package = folder.join("package.json");
    let odd = || not_understood(&package, ", and pi may take another file in its place");
    let Ok(all) = object(&package, most) else {
        return odd();
    };
    match all.get("pi").and_then(|pi| pi.get("extensions")) {
        None => {}
        Some(Value::Array(list)) if list.is_empty() => {}
        Some(Value::Array(list)) => {
            if !list.iter().all(Value::is_string) {
                return odd();
            }
            let own = |entry: &Value| entry == NAME || *entry == format!("./{NAME}");
            if list.iter().any(own) {
                return Loads::Yes;
            }
            return not(
                &package,
                "names what pi loads from that folder, and bark's file is not among it",
                &format!("add `./{NAME}` to its `pi.extensions`"),
                ", and pi takes another file in its place",
            );
        }
        Some(_) => return odd(),
    }
    for name in ["index.ts", "index.js"] {
        let index = folder.join(name);
        if index.exists() {
            return not(
                &index,
                "is in the way: pi loads only that one from its folder",
                "move it into a folder of its own in there",
                ", and pi takes another file in its place",
            );
        }
    }
    by_lists(folder, most)
}

/// What the lists there hide from pi. The last line that fits the file counts.
fn by_lists(folder: &Path, most: u64) -> Loads {
    // Which list hides it, and whether that is sure.
    let mut hidden = None;
    for name in LISTS {
        let list = folder.join(name);
        let text = match read_file(&list, most) {
            Ok(None) => continue,
            Ok(Some(text)) => text,
            Err(_) => {
                hidden = Some((list, false));
                continue;
            }
        };
        for line in String::from_utf8_lossy(&text).split('\n') {
            match hides(line.strip_suffix('\r').unwrap_or(line)) {
                Hides::No => {}
                Hides::Shows => hidden = None,
                Hides::MaybeShows => hidden = hidden.map(|(list, _)| (list, false)),
                Hides::Yes => hidden = Some((list.clone(), true)),
                Hides::Maybe => hidden = Some((list.clone(), false)),
            }
        }
    }
    let Some((list, is_sure)) = hidden else {
        return Loads::Yes;
    };
    let (what, state) = if is_sure {
        (
            "leaves bark's file out",
            ", and another file there turns it off",
        )
    } else {
        (
            "has a line that may leave bark's file out",
            ", and another file there may turn it off",
        )
    };
    let then = format!("add the line `!{NAME}` at its end");
    not(&list, what, &then, state)
}

enum Hides {
    No,
    Yes,
    Maybe,
    /// It takes back what a line before it says about the file.
    Shows,
    MaybeShows,
}

/// What a line of such a list says about the file.
fn hides(line: &str) -> Hides {
    if line == format!("!{NAME}") || line == format!("!/{NAME}") {
        return Hides::Shows;
    }
    let pattern = line.trim();
    if pattern.is_empty() || pattern.starts_with('#') {
        return Hides::No;
    }
    if let Some(shown) = line.strip_prefix('!') {
        let is_other = is_plain(shown) && !shown.to_ascii_lowercase().contains(NAME);
        return if is_other {
            Hides::No
        } else {
            Hides::MaybeShows
        };
    }
    // Large and small letters are the same there.
    let is = |fits: bool| if fits { Hides::Yes } else { Hides::No };
    if let Some(end) = pattern.strip_prefix('*')
        && !end.contains('/')
        && (end.is_empty() || is_plain(end))
    {
        return is(NAME.ends_with(&end.to_ascii_lowercase()));
    }
    // With a `/` at its end it is for folders.
    if !is_plain(pattern.strip_suffix('/').unwrap_or(pattern)) {
        return Hides::Maybe;
    }
    let path = pattern.strip_prefix('/').unwrap_or(pattern);
    is(path.eq_ignore_ascii_case(NAME))
}

/// The object in this file, and an empty one where there is no file or nothing in it, as pi takes it.
fn object(file: &Path, most: u64) -> Result<Map<String, Value>, ()> {
    let text = read_file(file, most).map_err(|_| ())?.unwrap_or_default();
    if text.is_empty() {
        return Ok(Map::new());
    }
    let text = text.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&text);
    serde_json::from_slice(text).map_err(|_| ())
}
