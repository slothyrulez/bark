use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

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

/// Machines and sessions from before `bark/5` make ids of version 4, and messages with such an id may still wait.
#[test]
fn an_id_of_version_4_is_still_accepted() {
    let old: MessageId = "67e55044-10b1-426f-9247-bb680e5fe0c8".parse().unwrap();
    assert_eq!(MessageId::from_bytes(*old.as_bytes()), Ok(old));
}

/// The others are the same everywhere or hold what bark never writes. The last two have a variant that no id of bark has.
#[test]
fn no_other_kind_of_id_is_accepted() {
    for text in [
        "00000000-0000-0000-0000-000000000000",
        "ffffffff-ffff-ffff-ffff-ffffffffffff",
        "c232ab00-9414-11ec-b3c8-9f6bdeced846",
        "5df41881-3aed-3515-88a7-2f4a814cf09e",
        "2ed6657d-e927-568b-95e1-2665a8aea6a2",
        "1ec9414c-232a-6b00-b3c8-9f6bdeced846",
        "2489e9ad-2ee2-8e00-8ec9-32d5f69181c0",
        "67e55044-10b1-426f-1247-bb680e5fe0c8",
        "01890a5d-ac96-774b-3cce-b302099a8057",
    ] {
        assert_eq!(text.parse::<MessageId>(), Err(MessageIdError), "{text}");
    }
}

/// So whoever reads them can put them in the order in which one machine wrote them.
#[test]
fn a_later_id_is_greater_also_as_text() {
    let ids: Vec<_> = (0..1000).map(|_| MessageId::random()).collect();
    assert!(ids.is_sorted());
    let texts: Vec<_> = ids.iter().map(MessageId::to_string).collect();
    assert!(texts.is_sorted());
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let time = texts[0].replace('-', "");
    let time = u128::from_str_radix(&time[..12], 16).unwrap();
    assert!(since.as_millis().abs_diff(time) < 60_000, "{time}");
}

/// A node from before `bark/5` takes no other.
#[test]
fn an_id_for_an_older_node_is_of_version_4_and_always_the_same_one() {
    let ids: Vec<_> = (0..1000).map(|_| MessageId::random()).collect();
    let older: HashSet<_> = ids.iter().map(MessageId::for_older).collect();
    assert_eq!(older.len(), 1000);
    for id in &ids {
        let older = id.for_older();
        assert_eq!(&older.to_string()[14..15], "4");
        assert_eq!(older, id.for_older());
        assert_eq!(older, older.for_older());
        assert_eq!(MessageId::from_bytes(*older.as_bytes()), Ok(older));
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
