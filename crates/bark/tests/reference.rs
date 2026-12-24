//! `docs/reference.md` names all that bark has. Whoever adds something hears of it here.

mod place;
mod server;

use std::fs;
use std::path::Path;
use std::process::Command;

use bark_node::{Reason, Refusal, Step};
use bark_testkit::process::run;
use place::{BARK, Place};
use serde_json::{Value, json};
use server::Server;

fn page() -> String {
    let page = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference.md");
    fs::read_to_string(page).unwrap()
}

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
    let ran = run(Command::new(BARK).args(args).arg("-h"));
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

fn has_command(part: &str, command: &[&str]) {
    let (help, name) = (help(command), command.join(" "));
    for title in ["Arguments:", "Options:"] {
        for it in listed(&help, title) {
            assert!(
                has(part, &it),
                "`bark {name}` has {it}, but the page does not"
            );
        }
    }
    for below in listed(&help, "Commands:") {
        let command = [command, &[&below]].concat();
        let named = part.contains(&format!("`bark {name} {below}`"));
        assert!(named, "`bark {name}` has {below}, but the page does not");
        has_command(part, &command);
    }
}

#[test]
fn it_has_each_command_with_its_options() {
    let page = page();
    let commands = listed(&help(&[]), "Commands:");
    assert!(commands.len() > 10, "{commands:?}");
    for command in &commands {
        has_command(part(&page, &format!("### `bark {command}`")), &[command]);
    }
}

#[test]
fn it_has_each_tool_with_its_fields() {
    let (page, place) = (page(), Place::new());
    let mut server = Server::ready(&place, "/src/web");
    let tools = server.ask("tools/list", json!({}))["result"]["tools"].take();
    let tools = tools.as_array().unwrap();
    assert!(tools.len() >= 5, "{tools:?}");
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let part = part(&page, &format!("### `{name}`"));
        let fields = tool["inputSchema"]["properties"].as_object();
        for field in fields.into_iter().flat_map(|fields| fields.keys()) {
            let has = part.contains(&format!("`{field}`"));
            assert!(has, "`{name}` has {field}, but the page does not");
        }
    }
}

/// The next one, and its word in `bark log --json`, which is written here a second time. The compiler finds a
/// step that is missing.
fn next_step(step: Option<Step>) -> Option<(&'static str, Step)> {
    Some(match step {
        None => ("queued", Step::Queued),
        Some(Step::Queued) => ("held_back", Step::HeldBack(Refusal::MailboxFull)),
        Some(Step::HeldBack(_)) => ("delivered", Step::Delivered),
        Some(Step::Delivered) => ("arrived", Step::Arrived),
        Some(Step::Arrived) => ("listed", Step::Listed),
        Some(Step::Listed) => ("acknowledged", Step::Acked),
        Some(Step::Acked) => ("expired", Step::Expired),
        Some(Step::Expired) => ("refused", Step::Refused(None)),
        Some(Step::Refused(_)) => return None,
    })
}

fn next_reason(reason: Option<Reason>) -> Option<Reason> {
    Some(match reason {
        None => Reason::Unpaired,
        Some(Reason::Unpaired) => Refusal::MailboxFull.into(),
        Some(Reason::Refused(refusal)) => match refusal {
            Refusal::MailboxFull => Refusal::UnknownRecipient.into(),
            Refusal::UnknownRecipient => Refusal::TooLarge.into(),
            Refusal::TooLarge => Refusal::BadSignature.into(),
            Refusal::BadSignature => Refusal::TooDeep.into(),
            Refusal::TooDeep => Refusal::NotTheirs.into(),
            Refusal::NotTheirs => return None,
        },
    })
}

#[test]
fn it_has_each_step_and_each_reason() {
    let page = page();
    let part = part(&page, "## What became of it");
    let mut last = None;
    while let Some((word, step)) = next_step(last) {
        assert!(part.contains(&format!("| `{word}` |")), "{word}");
        last = Some(step);
    }
    let mut last = None;
    while let Some(reason) = next_reason(last) {
        let word = serde_json::to_value(reason).unwrap();
        let Value::String(word) = word else {
            panic!("{word}")
        };
        assert!(part.contains(&format!("| `{word}` |")), "{word}");
        last = Some(reason);
    }
}
