//! How the text of another agent is shown. It may try to pass for something else: for the user, for
//! Claude Code, or for nothing at all.

use bark_node::is_invisible;

/// The text as it can be shown, and how many invisible characters it had.
pub fn clean(text: &str) -> (String, usize) {
    let lines = text.replace("\r\n", "\n");
    let mut hidden = 0;
    let mut shown = String::with_capacity(lines.len());
    for char in lines.chars() {
        match char {
            '\n' | '\t' => shown.push(char),
            '\r' => shown.push('\n'),
            // Other ways to end a line. JSON may hold them in a string, where a `\n` would break it.
            '\u{85}' | '\u{2028}' | '\u{2029}' => {
                shown.push(' ');
                hidden += 1;
            }
            _ if char.is_control() || is_invisible(char) => hidden += 1,
            _ => shown.push(char),
        }
    }
    (shown, hidden)
}

/// The same with nothing in it that looks like a tag. Claude Code marks what it says itself with tags, and a
/// text could end one early or open its own. JSON stays the same to whoever parses it.
pub fn without_tags(text: &str) -> String {
    text.replace('<', "\\u003c").replace('>', "\\u003e")
}
