use std::collections::HashSet;

use bark_proto::{MessageId, MessageIdError};

#[test]
fn ids_made_apart_never_meet() {
    let ids: HashSet<_> = (0..10_000).map(|_| MessageId::random()).collect();
    assert_eq!(ids.len(), 10_000);
}

#[test]
fn an_id_prints_back_as_it_was_written() {
    let id = MessageId::random();
    assert_eq!(id.to_string().parse(), Ok(id));
}

/// One id has one spelling, or the same message could be signed and stored under two.
#[test]
fn an_id_has_one_spelling() {
    let text = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    assert_eq!(text.parse::<MessageId>().unwrap().to_string(), text);
    for other in [
        text.to_uppercase(),
        text.replace('-', ""),
        format!("{{{text}}}"),
        format!("urn:uuid:{text}"),
        format!(" {text}"),
        text[1..].to_owned(),
        String::new(),
    ] {
        assert_eq!(other.parse::<MessageId>(), Err(MessageIdError), "{other:?}");
    }
}

/// Other kinds of UUID are not random: they hold a time, or are the same everywhere. The last one
/// claims to be random but has a variant that `random` never makes.
#[test]
fn only_random_ids_are_accepted() {
    for text in [
        "00000000-0000-0000-0000-000000000000",
        "01890a5d-ac96-774b-bcce-b302099a8057",
        "67e55044-10b1-426f-1247-bb680e5fe0c8",
    ] {
        assert_eq!(text.parse::<MessageId>(), Err(MessageIdError), "{text}");
    }
}

#[test]
fn its_bytes_are_read_again_and_others_are_none() {
    let id = MessageId::random();
    assert_eq!(MessageId::from_bytes(*id.as_bytes()), Ok(id));
    // Another version, and another variant.
    for (at, byte) in [(6, 0x10), (8, 0x00)] {
        let mut bytes = *id.as_bytes();
        bytes[at] = byte;
        assert_eq!(MessageId::from_bytes(bytes), Err(MessageIdError));
    }
}
