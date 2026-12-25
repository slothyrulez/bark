//! What `docs/reference.md` must have: every command and option that a program's own help lists. Whoever adds
//! one hears of it from the test that uses this.

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::process::run;

/// The page, as the repository has it.
pub fn page() -> String {
    let page = crate::repository().join("docs/reference.md");
    fs::read_to_string(page).unwrap()
}

/// From one heading to the next one of the same depth, or a higher one.
#[track_caller]
pub fn part<'a>(page: &'a str, heading: &str) -> &'a str {
    let start = page.find(&format!("\n{heading}\n"));
    let start = start.unwrap_or_else(|| panic!("the page has no part {heading:?}")) + 1;
    let depth = heading.bytes().take_while(|byte| *byte == b'#').count();
    let rest = &page[start + heading.len()..];
    let ends = (1..=depth).filter_map(|depth| rest.find(&format!("\n{} ", "#".repeat(depth))));
    &rest[..ends.min().unwrap_or(rest.len())]
}

/// The short help of a command: the long one has descriptions between the names.
#[track_caller]
pub fn help(program: &Path, args: &[&str]) -> String {
    let ran = run(Command::new(program).args(args).arg("-h"));
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

/// The names in the lines below `title`.
pub fn listed(help: &str, title: &str) -> Vec<String> {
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
pub fn has(part: &str, name: &str) -> bool {
    let inside = |it: char| it.is_alphanumeric() || ['-', '_'].contains(&it);
    part.match_indices(name).any(|(at, _)| {
        !part[..at].ends_with(inside) && !part[at + name.len()..].starts_with(inside)
    })
}

/// Fails unless this part of the page has all arguments and options of the command, and all that is below it.
#[track_caller]
pub fn has_command(part: &str, program: &Path, command: &[&str]) {
    let help = help(program, command);
    let name = [&[program.file_name().unwrap().to_str().unwrap()], command].concat();
    let name = name.join(" ");
    for title in ["Arguments:", "Options:"] {
        for it in listed(&help, title) {
            assert!(has(part, &it), "`{name}` has {it}, but the page does not");
        }
    }
    for below in listed(&help, "Commands:") {
        let command = [command, &[&below]].concat();
        let named = part.contains(&format!("`{name} {below}`"));
        assert!(named, "`{name}` has {below}, but the page does not");
        has_command(part, program, &command);
    }
}
