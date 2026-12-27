//! The file of bark that pi loads. It is fixed but for the path of bark.

use std::path::Path;

use bark_client::shown;

/// Each text that a bark has written, the one of now first. When it changes, the old one goes to the end of this
/// list: a bark that did not know it any more would leave its own file behind, and take it for somebody else's. One that
/// went out with a release stays there word for word, so take it from the tag, not from the branch that you began on.
const TEXTS: [&str; 3] = [
    include_str!("bark.js"),
    include_str!("bark-2.js"),
    include_str!("bark-1.js"),
];
/// What stands in them for the path.
const PATH: &str = "\"/the/path/of/bark\"";

/// Longer than any of these with any path is: then it is not bark's.
pub const LONGEST: u64 = 64 * 1024;

/// A file that a bark wrote.
pub struct Script {
    /// The bark that it starts.
    pub bark: String,
    /// It has the text of now.
    pub is_now: bool,
}

/// The file for this bark. The path is in it as JSON, which JavaScript reads as the same text: no path can end the
/// text and go on as code. What a terminal does not show is written out, so that the plan shows what is written.
pub fn render(bark: &str) -> String {
    rendered(TEXTS[0], bark)
}

fn rendered(text: &str, bark: &str) -> String {
    let path = serde_json::Value::from(bark).to_string();
    text.replacen(PATH, &shown::json(&path), 1)
}

/// `None` for whatever no bark has written, also if only a sign of it is another one.
pub fn parse(file: &[u8]) -> Option<Script> {
    let file = std::str::from_utf8(file).ok()?;
    TEXTS.iter().enumerate().find_map(|(number, text)| {
        let (before, after) = text.split_once(PATH)?;
        let path = file.strip_prefix(before)?.strip_suffix(after)?;
        let bark: String = serde_json::from_str(path).ok()?;
        let is_barks = Path::new(&bark).is_absolute()
            && Path::new(&bark)
                .file_name()
                .is_some_and(|name| name == "bark");
        (is_barks && rendered(text, &bark) == file).then_some(Script {
            bark,
            is_now: number == 0,
        })
    })
}
