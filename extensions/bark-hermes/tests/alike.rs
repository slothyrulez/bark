//! The plugins of Hermes and of OpenCode do the same work in two languages, so nothing but this keeps them alike.

use bark_client::NOT_YET;

const PYTHON: &str = include_str!("../src/plugin/__init__.py");
const JAVASCRIPT: &str = include_str!("../../bark-opencode/src/server.js");
/// Both talk to a program that this is a part of.
const RUST: &str = include_str!("../../../crates/bark-client/src/session.rs");

/// What stands between the two in the only place that begins so.
#[track_caller]
fn part<'a>(text: &'a str, before: &str, after: &str) -> &'a str {
    let mut found = text.split(before).skip(1);
    let rest = found.next().unwrap_or_else(|| panic!("no {before:?}"));
    assert!(found.next().is_none(), "more than one {before:?}");
    rest.split_once(after).expect(after).0
}

#[track_caller]
fn number(text: &str, before: &str, after: &str) -> u64 {
    part(text, before, after).replace('_', "").parse().unwrap()
}

#[test]
fn both_wait_as_long() {
    for name in ["LOOK", "KEPT", "PAUSE", "LIST"] {
        let seconds = number(PYTHON, &format!("\n{name} = "), "\n");
        let milliseconds = number(JAVASCRIPT, &format!("\nconst {name} = "), ";");
        assert_eq!(seconds * 1_000, milliseconds, "{name}");
    }
    let pause = number(PYTHON, "\nPAUSE = ", "\n");
    assert_eq!(
        pause,
        NOT_YET.as_secs(),
        "a wake that failed is tried again"
    );
}

#[test]
fn both_say_the_same_of_a_call_that_failed() {
    for name in ["NOT_DONE", "NOT_CERTAIN"] {
        let python = part(PYTHON, &format!("\n{name} = \""), "\"\n");
        let javascript = part(JAVASCRIPT, &format!("\nconst {name} = \""), "\";\n");
        assert_eq!(python, javascript, "{name}");
    }
}

#[test]
fn both_take_the_same_ids_for_a_conversation() {
    let python = part(PYTHON, "\nPLAIN = re.compile(r\"", "\")\n");
    let javascript = part(
        JAVASCRIPT,
        "\nconst isPlain = (id) => isText(id) && /^",
        "$/.test(id);\n",
    );
    assert_eq!(python, javascript);
    assert!(PYTHON.contains("PLAIN.fullmatch(") && !PYTHON.contains("PLAIN.match("));
}

#[test]
fn all_three_speak_the_same_version() {
    let rust = number(RUST, "\nconst VERSION: u32 = ", ";");
    assert_eq!(number(PYTHON, "\nVERSION = ", "\n"), rust);
    assert_eq!(number(JAVASCRIPT, "\nconst VERSION = ", ";"), rust);
}
