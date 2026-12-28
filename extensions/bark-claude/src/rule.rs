//! How Claude Code writes a rule about reading, and which paths such a rule can name. All of it as Claude Code 2.1.358 was seen
//! to do it.

use std::path::{Path, PathBuf};

use bark_client::received::{Form, lies_in, meets};

pub static FORM: Form = Form {
    agent: "Claude Code",
    // The path begins with the second `/`. With one alone it would be meant from the folder of the settings.
    around: ("Read(/", "/**)"),
    escaped: &['*', '[', ']'],
    cannot,
    about,
};

/// What no spelling names, or what Claude Code asks about whatever the rules say: these mean something else on Windows.
fn cannot(path: &str) -> Option<&'static str> {
    let is_short =
        |(at, _): (usize, &str)| path[at + 1..].starts_with(|next: char| next.is_ascii_digit());
    // What JavaScript takes for white space.
    let ends_oddly = |last: char| last == '.' || last == '\u{feff}' || last.is_whitespace();
    if path.contains('?') {
        Some("a `?` in it")
    } else if path.contains('\\') {
        Some("a `\\` in it")
    } else if path.split('/').any(|name| name.ends_with(ends_oddly)) {
        Some("a name in it that ends with a dot or white space")
    } else if path.match_indices('~').any(is_short) {
        Some("a `~` before a digit in it")
    } else {
        None
    }
}

/// What it says no to, it is sure of. Of the rest it is not: this is not how Claude Code compares. A path that is not full is
/// about the folder where a session stands, which is not this one.
fn about(rule: &str, folder: &Path) -> bool {
    if ["*", "Read", "Read(*)"].contains(&rule) {
        return true;
    }
    let path = rule
        .strip_prefix("Read(")
        .and_then(|it| it.strip_suffix(')'));
    let path = match path {
        Some(path) if path.starts_with("//") => path[1..].to_owned(),
        Some(path) if path.starts_with("~/") => match std::env::home_dir() {
            Some(home) => home.to_string_lossy().into_owned() + &path[1..],
            None => return true,
        },
        _ => return false,
    };
    let mut path = path.as_str();
    while let Some(shorter) = path.strip_suffix("/**") {
        path = shorter;
    }
    let Some(open) = path.find(['*', '?', '[', '\\']) else {
        return meets(&PathBuf::from("/").join(path), folder, true);
    };
    let begins = path[..open].rfind('/').map_or("/", |end| &path[..=end]);
    let begins = Path::new(begins);
    // Whoever names this very folder means what is in it, also only some of it.
    lies_in(begins, folder, true) || (meets(begins, folder, true) && !is_of_others(path, folder))
}

/// Whether what such a rule names at its end can only be some files in the folder, such as `*.pem` or `.env`: neither the folder nor
/// one above it has that name.
fn is_of_others(path: &str, folder: &Path) -> bool {
    let last = path.rsplit('/').next().unwrap_or_default().to_lowercase();
    let (any, end) = match last.strip_prefix('*') {
        Some(end) => (true, end),
        None => (false, last.as_str()),
    };
    if end.contains(['*', '?', '[', '\\']) {
        return false;
    }
    let folder = folder.to_string_lossy().to_lowercase();
    let has = |name: &str| {
        if any {
            name.ends_with(end)
        } else {
            name == end
        }
    };
    !folder.split('/').any(has)
}
