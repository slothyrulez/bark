//! `docs/reference.md` names all that bark has. Whoever adds something hears of it here.

mod place;
mod server;

use std::path::Path;

use bark_node::{Reason, Refusal, Step};
use bark_testkit::reference::{has_command, help, listed, page, part};
use place::{BARK, Place};
use serde_json::{Value, json};
use server::Server;

#[test]
fn it_has_each_command_with_its_options() {
    let page = page();
    let bark = Path::new(BARK);
    let commands = listed(&help(bark, &[]), "Commands:");
    assert!(commands.len() > 10, "{commands:?}");
    for command in &commands {
        let part = part(&page, &format!("### `bark {command}`"));
        has_command(part, bark, &[command]);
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
            Refusal::NotTheirs => Refusal::OneAtATime.into(),
            Refusal::OneAtATime => Refusal::NoRoom.into(),
            Refusal::NoRoom => Refusal::FilesTooLarge.into(),
            Refusal::FilesTooLarge => Refusal::FilesChanged.into(),
            Refusal::FilesChanged => Refusal::BadFiles.into(),
            Refusal::BadFiles => return None,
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
