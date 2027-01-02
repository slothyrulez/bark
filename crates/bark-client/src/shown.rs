//! How bark and its extensions show a text that somebody else wrote, among their own words: a file that an
//! agent reads, the agent about such a file, the name of a folder, or the user. A project's files are written by
//! whoever wrote the repository, so a line break or a code for the terminal in them is written out.
//!
//! Only for what is shown. What is written into a file of an agent, or given to a shell, is not made here.

use std::fmt::Write as _;
use std::path::Path;

/// How much is shown of a text that somebody else wrote, in characters, and of what a program printed, in lines.
const LONGEST: usize = 300;
const MOST_LINES: usize = 20;

/// Whether a terminal shows this character as itself and in its own place. Letters of other alphabets only in a
/// path, which somebody must know again. But not the few here that show as nothing, and not the marks of the
/// Latin letters that sit on the sign before them. This is no full list: other alphabets have such marks too,
/// and they pass as letters.
fn shows(it: char, letters: bool) -> bool {
    let unseen = matches!(it, '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}')
        || matches!(it, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}')
        || matches!(it, '\u{20D0}'..='\u{20FF}' | '\u{FE20}'..='\u{FE2F}');
    it == ' ' || it.is_ascii_graphic() || (letters && it.is_alphanumeric() && !unseen)
}

/// A text as it is shown among the words of bark, whoever wrote it. Whatever could start a line, move the cursor
/// or hide is written out. Then the backslash too, so that the text can be told from what was written out.
/// `letters` is for a path, which somebody must know again: the letters of other alphabets stay.
pub fn visible(text: &str, letters: bool) -> String {
    if text.chars().all(|it| shows(it, letters)) {
        return text.into();
    }
    let mut seen = String::new();
    for it in text.chars() {
        if it != '\\' && shows(it, letters) {
            seen.push(it);
        } else {
            seen.extend(it.escape_default());
        }
    }
    seen
}

/// A folder for somebody who knows their own home: that is `~`, as a shell writes it.
pub fn from_home(folder: &str, home: Option<&Path>) -> String {
    // Who has the root of the disk as home has everything in it.
    let home = home.filter(|home| home.is_absolute() && home.parent().is_some());
    match home.and_then(|home| Path::new(folder).strip_prefix(home).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", said(&rest.to_string_lossy(), true)),
        None => said(folder, true),
    }
}

/// The start of a text, as much as somebody reads, and the word for it when the rest was cut.
fn start(text: &str) -> (String, &'static str) {
    let mut rest = text.chars();
    let start = rest.by_ref().take(LONGEST).collect();
    let cut = if rest.next().is_some() {
        "… (cut)"
    } else {
        ""
    };
    (start, cut)
}

/// Such a text as one word, in quotes unless it is plain.
pub fn said(text: &str, letters: bool) -> String {
    let (start, cut) = start(text);
    format!("{}{cut}", word(&visible(&start, letters)))
}

/// The same with all of it, for what somebody has to find again or to write themselves.
pub fn whole(text: &str) -> String {
    word(&visible(text, true))
}

/// A path that somebody must know again, whole: the system limits how long one is, and its end names the file.
pub fn path(path: &Path) -> String {
    whole(&path.to_string_lossy())
}

/// A command of bark's own with what it was given, as somebody would type it in a shell, as long as nothing in
/// it had to be written out: `visible` of each word tells.
pub fn command(args: &[impl AsRef<str>]) -> String {
    let words = args.iter().map(|arg| word(&visible(arg.as_ref(), true)));
    words.collect::<Vec<_>>().join(" ")
}

/// What another program printed, for after a sentence of bark that leads it in. Such a program repeats what its
/// files say. Each line is moved in by four spaces, so that it stands apart from the lines of bark: in a narrow
/// window a long one still wraps to the left edge. Nothing, if it printed nothing.
pub fn moved_in(printed: &str) -> String {
    let mut lines = printed.trim().lines();
    let mut said = String::new();
    for line in lines.by_ref().take(MOST_LINES) {
        let (start, cut) = start(line);
        match visible(&start, false) {
            line if line.is_empty() => said.push('\n'),
            line => said.push_str(&format!("\n    {line}{cut}")),
        }
    }
    let more = lines.count();
    if more > 0 {
        said.push_str(&format!("\n    … ({more} more lines)"));
    }
    said
}

/// JSON to show, in which a sign that a terminal would not show as itself is written as JSON writes one, such as
/// `\u009b`. `serde_json` does that only for the signs below the space. This is for JSON that `serde_json` wrote:
/// there such a sign can only be inside a text, so it is the same JSON to whoever reads it. In JSON of somebody
/// else a tab may stand between two values, and written out it would be none.
pub fn json(json: &str) -> String {
    let mut plain = String::with_capacity(json.len());
    for it in json.chars() {
        if it == '\n' || shows(it, true) {
            plain.push(it);
        } else {
            for unit in it.encode_utf16(&mut [0; 2]) {
                let _ = write!(plain, "\\u{unit:04x}");
            }
        }
    }
    plain
}

fn word(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+=".contains(c);
    // Empty is a word too, and without quotes nobody would see it.
    if !text.is_empty() && text.chars().all(plain) {
        return text.into();
    }
    format!("'{}'", text.replace('\'', r"'\''"))
}
