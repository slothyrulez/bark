use std::collections::HashSet;

use bark_proto::{MailboxId, MailboxIdError, MessageId};

#[test]
fn ids_made_apart_never_meet() {
    let ids: HashSet<_> = (0..10_000).map(|_| MailboxId::random()).collect();
    assert_eq!(ids.len(), 10_000);
}

/// An agent sees only the end. The start is the time, and mailboxes that were there before all got their id at once.
#[test]
fn the_ends_of_ids_made_at_once_differ() {
    let ids: Vec<_> = (0..1000).map(|_| MailboxId::random()).collect();
    let ends: HashSet<_> = ids.iter().map(MailboxId::end).collect();
    assert_eq!(ends.len(), ids.len());
    for id in ids {
        assert_eq!(id.end().len(), 12);
        assert!(id.to_string().ends_with(&format!("-{}", id.end())));
    }
}

#[test]
fn an_id_has_one_spelling() {
    let text = "01890a5d-ac96-774b-bcce-b302099a8057";
    let id: MailboxId = text.parse().unwrap();
    assert_eq!(id.to_string(), text);
    assert_eq!(serde_json::to_string(&id).unwrap(), format!("{text:?}"));
    for other in [
        text.to_uppercase(),
        text.replace('-', ""),
        format!("{{{text}}}"),
        format!(" {text}"),
        text[1..].to_owned(),
        String::new(),
    ] {
        assert_eq!(other.parse::<MailboxId>(), Err(MailboxIdError), "{other:?}");
    }
}

/// None was ever made of version 4.
#[test]
fn only_ids_of_version_7_are_accepted() {
    for text in [
        "00000000-0000-0000-0000-000000000000",
        "67e55044-10b1-426f-9247-bb680e5fe0c8",
        "01890a5d-ac96-774b-3cce-b302099a8057",
    ] {
        assert_eq!(text.parse::<MailboxId>(), Err(MailboxIdError), "{text}");
    }
    let message = MessageId::random().to_string();
    assert!(message.parse::<MailboxId>().is_ok());
}
