//! `docs/reference.md` names what this program has. Whoever adds an option hears of it here.

use std::path::Path;

use bark_testkit::reference::{has, has_command, help, listed, page, part};

#[test]
fn the_reference_has_each_command_with_its_options() {
    let (page, program) = (page(), Path::new(env!("CARGO_BIN_EXE_bark-opencode")));
    let help = help(program, &[]);
    let commands = listed(&help, "Commands:");
    assert_eq!(
        commands,
        [
            "setup", "state", "tools", "session", "wait", "unread", "wake"
        ]
    );
    for command in &commands {
        let part = part(&page, &format!("### `bark-opencode {command}`"));
        has_command(part, program, &[command]);
        // What comes before a command, such as `--version`, has no part of its own.
        let before = listed(&help, "Options:");
        assert!(before.len() >= 2, "{before:?}");
        for option in before {
            let has = has(part, &option);
            assert!(has, "`bark-opencode` has {option}, but the page does not");
        }
    }
}
