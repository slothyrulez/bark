//! How Antigravity writes a rule about reading: the path as it is, for the folder and all that is in it. All of it as Antigravity
//! 1.6.4 was seen to do it.

use std::path::Path;

use bark_client::received::{Form, meets};

pub static FORM: Form = Form {
    agent: "Antigravity",
    around: ("read_file(", ")"),
    escaped: &[],
    cannot: |_| None,
    // Without the parentheses, as a pattern or with a `~` it does nothing there, and the case of the letters counts.
    about: |rule, folder| {
        let path = rule
            .strip_prefix("read_file(")
            .and_then(|it| it.strip_suffix(')'));
        path.is_some_and(|path| {
            path == "*" || (path.starts_with('/') && meets(Path::new(path), folder, false))
        })
    },
};
