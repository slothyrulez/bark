//! What matters to bark in the settings of OpenCode 2.6.7: a server `bark`, and whether its user turned a plugin off. Its
//! files are JSON in which comments and a comma after the last value are allowed. bark reads such a one, and changes only
//! plain JSON: it takes one entry out by its place in the text, so that everything else stays as its user wrote it.

use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};

use bark_client::setup::{Unread, key, keys};
use bark_client::{NotRead, read_file, shown};
use serde_json::{Map, Value};

/// The files in its folder, in the order in which they count: what the second says comes after the first.
pub const FILES: [&str; 2] = ["opencode.json", "opencode.jsonc"];
/// That of a window.
pub const WINDOW: &str = "cli.json";
/// Where a server `bark` may be: as OpenCode writes it, and as it did before 2.0, which it still reads.
const PLACES: [&[&str]; 2] = [&["mcp", "servers", "bark"], &["mcp", "bark"]];

/// Some editors put it before the text. OpenCode reads past it.
const MARK: char = '\u{feff}';

/// One of these files.
pub struct Settings {
    pub file: PathBuf,
    pub text: String,
    has_mark: bool,
    all: Map<String, Value>,
    /// It has no comment and no comma too many.
    pub is_plain: bool,
}

/// A server with the name `bark`.
pub struct Server {
    pub path: &'static [&'static str],
    /// `Err` when it starts no bark, with why not.
    pub entry: Result<Entry, &'static str>,
}

/// It starts a bark: a program of that name with `mcp` for its only argument.
pub struct Entry {
    /// What it starts. For looking at the file, never for saying.
    pub command: String,
    pub off: bool,
    /// Its keys that bark's plugin does not stand for, as they may be said.
    more: Vec<String>,
}

impl Settings {
    /// `None` where there is no such file. The error is what is the matter with it.
    pub fn read(file: &Path, most: u64) -> Result<Option<Self>, Unread> {
        let named = shown::path(file);
        let text = match read_file(file, most) {
            Ok(None) => return Ok(None),
            Ok(Some(text)) => text,
            Err(NotRead::TooLong) => {
                return Err(Unread {
                    why: format!("{named} is too long for a file of OpenCode"),
                    too_long: true,
                });
            }
            Err(NotRead::NotAFile) => return Err(format!("{named} is not a file").into()),
            Err(NotRead::Failed(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Err(format!("{named} is a link to nothing").into());
            }
            Err(NotRead::Failed(error)) => {
                return Err(format!("{named} cannot be read: {error}").into());
            }
        };
        Self::of(file, text).map(Some)
    }

    /// What is in this file, for one who has read it.
    pub fn of(file: &Path, text: Vec<u8>) -> Result<Self, Unread> {
        let odd = |line: String| {
            let named = shown::path(file);
            Unread::from(format!(
                "{named} is not the JSON that OpenCode keeps there{line}"
            ))
        };
        let mut text = String::from_utf8(text).map_err(|_| odd(String::new()))?;
        let has_mark = text.starts_with(MARK);
        if has_mark {
            text.remove(0);
        }
        let plain = plain(&text);
        // Only the place: what serde says about a wrong value repeats that value.
        let all = serde_json::from_str(&plain)
            .map_err(|error| odd(format!(", at line {}", error.line())))?;
        Ok(Self {
            file: file.into(),
            has_mark,
            is_plain: plain == text,
            text,
            all,
        })
    }

    /// This text as it stands in the file.
    pub fn marked(&self, text: &str) -> String {
        match self.has_mark {
            true => format!("{MARK}{text}"),
            false => text.into(),
        }
    }

    /// Each server `bark` in it. There may be two.
    pub fn servers(&self) -> impl Iterator<Item = Server> {
        PLACES.into_iter().filter_map(|path| {
            let entry = Entry::parse(at(&self.all, path)?, path);
            Some(Server { path, entry })
        })
    }

    /// Its text without these servers. `None` when bark cannot say for sure that nothing else would change.
    pub fn without(&self, servers: &[Server]) -> Option<String> {
        let mut text = self.text.clone();
        let mut left = Value::Object(self.all.clone());
        for Server { path, .. } in servers {
            let cut = cut(&text, path)?;
            text.replace_range(cut, "");
            let (last, before) = path.split_last()?;
            let holds = before
                .iter()
                .try_fold(&mut left, |it, name| it.get_mut(*name))?;
            holds.as_object_mut()?.remove(*last)?;
        }
        (serde_json::from_str::<Value>(&text).ok()? == left).then_some(text)
    }

    /// What its list `plugins` says about the plugin with this id, if anything: the last entry that fits it counts. What
    /// is no text there names a plugin to load.
    pub fn plugin(&self, id: &str) -> Option<bool> {
        let list = self.all.get("plugins")?.as_array()?;
        let says = |entry: &Value| {
            let entry = entry.as_str()?;
            let (pattern, on) = match entry.strip_prefix('-') {
                Some(pattern) => (pattern, false),
                None => (entry, true),
            };
            let is_its = fits(pattern, id) || pattern.strip_suffix(".*") == Some(id);
            is_its.then_some(on)
        };
        list.iter().rev().find_map(says)
    }
}

impl Entry {
    fn parse(entry: &Value, path: &[&str]) -> Result<Self, &'static str> {
        // Each form has its own word for that, and OpenCode passes over the other one.
        let (word, off) = match path.contains(&"servers") {
            true => ("disabled", true),
            false => ("enabled", false),
        };
        let entry = entry.as_object().ok_or("it is not an object")?;
        if entry.get("type").is_some_and(|its| its != "local") {
            return Err("it is not a local one");
        }
        let command = entry.get("command").and_then(Value::as_array);
        let command = command.ok_or("it has no list `command`")?;
        let words: Option<Vec<_>> = command.iter().map(Value::as_str).collect();
        let words = words.ok_or("its `command` is not a list of words")?;
        let Some((program, args)) = words.split_first() else {
            return Err("its `command` is empty");
        };
        if Path::new(program)
            .file_name()
            .is_none_or(|name| name != "bark")
        {
            return Err("its `command` is another program");
        }
        if args != ["mcp"] {
            return Err("its `command` is not `bark mcp` alone");
        }
        let mut more = Vec::new();
        for (name, value) in entry {
            let is_known = match name.as_str() {
                "type" | "command" => true,
                name => name == word && value.is_boolean(),
            };
            let named = key(name);
            if !is_known && !more.contains(&named) {
                more.push(named);
            }
        }
        Ok(Self {
            command: (*program).into(),
            off: entry.get(word) == Some(&Value::Bool(off)),
            more,
        })
    }

    /// What it has that would be lost with it.
    pub fn more(&self) -> Option<String> {
        keys(&self.more)
    }
}

/// How somebody finds an entry, such as `mcp.servers`.
pub fn folder(path: &[&str]) -> String {
    path[..path.len() - 1].join(".")
}

fn at<'a>(all: &'a Map<String, Value>, path: &[&str]) -> Option<&'a Value> {
    let (first, rest) = path.split_first()?;
    let its = all.get(*first)?;
    rest.iter().try_fold(its, |its, name| its.get(name))
}

/// Whether a pattern, in which `*` stands for any text, is that of the name.
fn fits(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(rest) = parts.next().and_then(|first| name.strip_prefix(first)) else {
        return false;
    };
    let parts: Vec<_> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    let mut rest = rest;
    for part in middle {
        let Some(found) = rest.find(part) else {
            return false;
        };
        rest = &rest[found + part.len()..];
    }
    rest.ends_with(last)
}

/// The same text as plain JSON, with a space for each sign of a comment and for a comma after the last value.
fn plain(text: &str) -> String {
    let mut plain = text.as_bytes().to_vec();
    let mut here = 0;
    // A comma after which nothing has come yet but spaces and comments.
    let mut comma = None;
    while let Some(sign) = plain.get(here).copied() {
        let is_comment = |second| sign == b'/' && plain.get(here + 1) == Some(&second);
        let end = if sign == b'"' {
            string(&plain, here)
        } else if is_comment(b'/') {
            let line = plain[here..].iter().position(|it| *it == b'\n');
            Some(line.map_or(plain.len(), |line| here + line))
        } else if is_comment(b'*') {
            let closed = plain[here + 2..].windows(2).position(|it| it == b"*/");
            closed.map(|closed| here + 2 + closed + 2)
        } else {
            Some(here + 1)
        };
        // What does not end is no JSON either.
        let Some(end) = end else { break };
        match sign {
            b'/' if end > here + 1 => {
                for it in &mut plain[here..end] {
                    if *it != b'\n' {
                        *it = b' ';
                    }
                }
            }
            b',' => comma = Some(here),
            b'}' | b']' => {
                if let Some(comma) = comma.take() {
                    plain[comma] = b' ';
                }
            }
            _ if sign.is_ascii_whitespace() => {}
            _ => comma = None,
        }
        here = end;
    }
    // Only whole comments became spaces, so it is UTF-8 as before.
    String::from_utf8(plain).unwrap_or_else(|_| text.into())
}

/// The part of the text that goes with this value: its name, and the comma that is one too many without it.
fn cut(text: &str, path: &[&str]) -> Option<Range<usize>> {
    let text = text.as_bytes();
    let mut object = space(text, 0);
    let (last, before) = path.split_last()?;
    for name in before {
        object = member(text, object, name)?.value;
    }
    let its = member(text, object, last)?;
    let end = value(text, its.value)?;
    let next = space(text, end);
    Some(match (text.get(next)?, its.comma) {
        (b',', _) => its.name..space(text, next + 1),
        (_, Some(comma)) => comma..end,
        // It was the only one.
        _ => object + 1..next,
    })
}

struct Member {
    /// Where its name begins, and its value.
    name: usize,
    value: usize,
    /// The comma before it.
    comma: Option<usize>,
}

/// Looks for a name in the object that begins here.
fn member(text: &[u8], object: usize, wanted: &str) -> Option<Member> {
    if text.get(object) != Some(&b'{') {
        return None;
    }
    let mut comma = None;
    let mut name = space(text, object + 1);
    loop {
        let end = string(text, name)?;
        let is: String = serde_json::from_slice(&text[name..end]).ok()?;
        let colon = space(text, end);
        let begins = space(text, colon + 1);
        if is == wanted {
            let value = begins;
            return Some(Member { name, value, comma });
        }
        let next = space(text, value(text, begins)?);
        if text.get(next) != Some(&b',') {
            return None;
        }
        comma = Some(next);
        name = space(text, next + 1);
    }
}

fn space(text: &[u8], from: usize) -> usize {
    let rest = text.get(from..).unwrap_or_default();
    let spaces = rest.iter().take_while(|it| it.is_ascii_whitespace());
    from + spaces.count()
}

/// Where the text in quotes that begins here ends.
fn string(text: &[u8], from: usize) -> Option<usize> {
    if text.get(from) != Some(&b'"') {
        return None;
    }
    let mut here = from + 1;
    loop {
        match text.get(here)? {
            b'"' => return Some(here + 1),
            b'\\' => here += 2,
            _ => here += 1,
        }
    }
}

/// Where the value that begins here ends, in what is known to be JSON.
fn value(text: &[u8], from: usize) -> Option<usize> {
    let mut here = from;
    let mut depth = 0_usize;
    loop {
        match text.get(here)? {
            b'"' => here = string(text, here)?,
            b'{' | b'[' => {
                depth += 1;
                here += 1;
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                here += 1;
            }
            _ if depth > 0 => {
                here += 1;
                continue;
            }
            // A number or a word.
            _ => {
                let rest = &text[here..];
                let is_end = |it: &u8| it.is_ascii_whitespace() || b",}]".contains(it);
                return Some(here + rest.iter().position(is_end)?);
            }
        }
        if depth == 0 {
            return Some(here);
        }
    }
}
