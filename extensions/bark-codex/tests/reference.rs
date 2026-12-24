//! `docs/reference.md` names what this program has. Whoever adds an option hears of it here.

use std::fs;
use std::process::Command;

use bark_testkit::process::run;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-codex");

/// The short help: the long one has descriptions between the names.
fn help(args: &[&str]) -> String {
    let ran = run(Command::new(PROGRAM).args(args).arg("-h"));
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// The first word of each line below `title`, without a short name such as `-h,`.
fn listed(help: &str, title: &str) -> Vec<String> {
    let lines = help.lines().skip_while(|line| *line != title).skip(1);
    let lines = lines.take_while(|line| !line.is_empty());
    let names = lines.filter_map(|line| line.split_whitespace().find(|word| !word.ends_with(',')));
    let names = names.map(str::to_owned);
    names
        .filter(|name| !["help", "--help"].contains(&name.as_str()))
        .collect()
}

#[test]
fn the_reference_has_each_command_with_its_options() {
    let page = bark_testkit::repository().join("docs/reference.md");
    let page = fs::read_to_string(page).unwrap();
    let commands = listed(&help(&[]), "Commands:");
    assert_eq!(commands, ["setup"]);
    for command in commands {
        let heading = format!("\n### `bark-codex {command}`\n");
        let start = page
            .find(&heading)
            .unwrap_or_else(|| panic!("no part {heading:?}"));
        let rest = &page[start + heading.len()..];
        let part = &rest[..rest.find("\n### ").unwrap_or(rest.len())];
        let options = [
            listed(&help(&[]), "Options:"),
            listed(&help(&[&command]), "Options:"),
        ];
        let options = options.concat();
        assert!(options.len() >= 4, "{options:?}");
        for option in options {
            assert!(
                part.contains(&option),
                "`bark-codex {command}` has {option}, but the page does not"
            );
        }
    }
}
