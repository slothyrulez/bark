//! How the text of another agent is shown. It may try to pass for something else: for the user, for
//! Claude Code, or for nothing at all.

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

/// JSON in which nothing looks like a tag. Claude Code marks what it says itself with tags, and a
/// text could end one early or open its own. It is the same JSON to whoever parses it.
pub fn without_tags(json: &str) -> String {
    json.replace('<', "\\u003c").replace('>', "\\u003e")
}

/// Unicode 17, `Default_Ignorable_Code_Point`: what is not displayed. It has the marks that turn the
/// direction of a text, and the tag characters that hide a whole text in another. And the marks for
/// annotations.
fn is_invisible(char: char) -> bool {
    matches!(
        char,
            '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}
