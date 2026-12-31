//! `docs/reference.md` names what this program has. Whoever adds an option hears of it here.

use std::fs;
use std::process::Command;

use bark_testkit::process::run;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-agy");

/// From one heading to the next one of the same depth, or a higher one.
fn part<'a>(page: &'a str, heading: &str) -> &'a str {
    let start = page.find(&format!("\n{heading}\n"));
    let start = start.unwrap_or_else(|| panic!("the page has no part {heading:?}")) + 1;
    let depth = heading.bytes().take_while(|byte| *byte == b'#').count();
    let rest = &page[start + heading.len()..];
    let ends = (1..=depth).filter_map(|depth| rest.find(&format!("\n{} ", "#".repeat(depth))));
    &rest[..ends.min().unwrap_or(rest.len())]
}

/// The short one: the long one has descriptions between the names.
fn help(args: &[&str]) -> String {
    let ran = run(Command::new(PROGRAM).args(args).arg("-h"));
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// The names in the lines below `title`.
fn listed(help: &str, title: &str) -> Vec<String> {
    let lines = help.lines().skip_while(|line| *line != title).skip(1);
    let lines = lines.take_while(|line| !line.is_empty());
    // A short name of an option comes first, as in `-h, --help`.
    let names = lines.filter_map(|line| line.split_whitespace().find(|word| !word.ends_with(',')));
    names
        .map(|name| name.trim_matches(['<', '>', '[', ']']).into())
        .filter(|name: &String| !["help", "--help"].contains(&name.as_str()))
        .collect()
}

/// As a word of its own: `--re` is not in `--remove`.
fn has(part: &str, name: &str) -> bool {
    let inside = |it: char| it.is_alphanumeric() || ['-', '_'].contains(&it);
    part.match_indices(name).any(|(at, _)| {
        !part[..at].ends_with(inside) && !part[at + name.len()..].starts_with(inside)
    })
}

#[test]
fn the_reference_has_each_command_with_its_options() {
    let page = bark_testkit::repository().join("docs/reference.md");
    let page = fs::read_to_string(page).unwrap();
    let all = help(&[]);
    let commands = listed(&all, "Commands:");
    assert_eq!(
        commands,
        ["setup", "hook", "state", "reads", "here", "wake"]
    );
    // What comes before a command, such as `--version`, has no part of its own. `setup` has it.
    let before = listed(&all, "Options:");
    assert_eq!(before, ["--bark", "--version"]);
    for command in &commands {
        let part = part(&page, &format!("### `bark-agy {command}`"));
        let help = help(&[command]);
        assert!(listed(&help, "Arguments:").is_empty(), "{help}");
        assert!(listed(&help, "Commands:").is_empty(), "{help}");
        let mut options = listed(&help, "Options:");
        if command == "setup" {
            assert_eq!(
                options,
                ["--bark", "--write", "--remove", "--wake", "--no-wake"]
            );
            options.extend(before.iter().cloned());
        } else {
            options.retain(|option| !before.contains(option));
        }
        for option in options {
            let has = has(part, &option);
            assert!(
                has,
                "`bark-agy {command}` has {option}, but the page does not"
            );
        }
    }
}
