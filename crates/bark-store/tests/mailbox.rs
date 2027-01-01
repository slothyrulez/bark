mod common;

use common::Handed;
use std::path::{Path, PathBuf};

use bark_proto::{
    Draft, EXPIRY_MAX, End, MachineKey, Message, MessageId, Refusal, SessionName, SigningKey,
    TEXT_MAX, Text, Verified,
};
use bark_store::{Acked, Held, Limits, Part, Receipt, Received, Store, StoreError, StoreKey};
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    message_bytes: 10,
    // Messages from another machine fill at most 3.
    mailbox_messages: 6,
};

async fn open(path: &Path) -> Store {
    Store::open(path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap()
}

async fn new() -> (TempDir, PathBuf, Store) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("bark.db");
    let mut store = open(&path).await;
    for mailbox in ["/web", "/db"] {
        store.enter(Path::new(mailbox), None).await.unwrap();
    }
    (folder, path, store)
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn key(machine: u8) -> MachineKey {
    SigningKey::from_bytes(&[machine; 32]).machine_key()
}

fn draft(from: &str, to: &str, text: &str) -> Draft {
    Draft {
        id: MessageId::random(),
        from: name(from),
        from_id: None,
        to: name(to),
        to_machine: key(1),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from(text),
    }
}

fn sign(machine: u8, draft: Draft) -> Verified {
    SigningKey::from_bytes(&[machine; 32]).sign(draft)
}

fn message(to: &str, text: &str) -> Verified {
    sign(2, draft("api", to, text))
}

/// What waits for a session.
async fn waiting(store: &mut Store, of: &str) -> Vec<Message> {
    let waiting = store.mailbox(&name(of), Part::ALL).await.unwrap().messages;
    waiting.into_iter().map(|waiting| waiting.message).collect()
}

fn texts(messages: &[Message]) -> Vec<&str> {
    messages
        .iter()
        .map(|message| message.text.as_str())
        .collect()
}

const FULL: Received = Received::Refused(Refusal::MailboxFull);

#[tokio::test]
async fn d02_a_repeated_message_is_accepted_again_and_stored_once() {
    let (_folder, path, mut store) = new().await;
    let message = message("web", "one");
    for _ in 0..3 {
        assert_eq!(
            store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap(),
            Received::Accepted
        );
        assert_eq!(
            waiting(&mut store, "web").await,
            [message.message().clone()]
        );
        drop(store);
        store = open(&path).await;
    }
}

#[tokio::test]
async fn d02_a_repeated_message_is_accepted_also_after_it_has_ended() {
    let (_folder, path, mut store) = new().await;
    let message = message("web", "one");
    store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap();
    store
        .ack(&name("web"), &key(2), message.message().id)
        .await
        .unwrap();
    drop(store);
    let mut store = open(&path).await;
    assert_eq!(
        store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap(),
        Received::Accepted
    );
    assert_eq!(
        waiting(&mut store, "web").await,
        [],
        "it does not come back"
    );
}

/// It was accepted before. A refusal now would tell its sender that it never arrived.
#[tokio::test]
async fn d02_a_repeated_message_is_accepted_also_when_it_no_longer_fits() {
    let (_folder, _, mut store) = new().await;
    let message = message("web", "one");
    store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap();
    for limits in [
        Limits {
            mailbox_messages: 1,
            ..LIMITS
        },
        Limits {
            message_bytes: 1,
            ..LIMITS
        },
    ] {
        assert_eq!(
            store.handed(&message, EXPIRY_MAX, &limits).await.unwrap(),
            Received::Accepted
        );
    }
}

#[tokio::test]
async fn d02_a_machine_cannot_block_a_message_by_using_its_id_first() {
    let (_folder, _, mut store) = new().await;
    let real = draft("api", "web", "real");
    let fake = Draft {
        text: Text::from("fake"),
        ..real.clone()
    };
    let id = real.id;
    for (machine, draft) in [(3, fake), (2, real)] {
        let message = sign(machine, draft);
        assert_eq!(
            store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap(),
            Received::Accepted
        );
    }
    assert_eq!(texts(&waiting(&mut store, "web").await), ["fake", "real"]);

    store.ack(&name("web"), &key(3), id).await.unwrap();
    assert_eq!(texts(&waiting(&mut store, "web").await), ["real"]);
}

#[tokio::test]
async fn a_message_is_taken_only_from_the_machine_that_signed_it() {
    let (_folder, _, mut store) = new().await;
    let message = message("web", "one");
    for by in [key(3), key(1)] {
        assert_eq!(
            store
                .receive(&key(1), &by, &message, EXPIRY_MAX, &LIMITS)
                .await
                .unwrap(),
            Received::Refused(Refusal::BadSignature)
        );
    }
    assert!(waiting(&mut store, "web").await.is_empty());
}

#[tokio::test]
async fn a_message_that_was_taken_once_is_still_refused_from_another_machine() {
    let (_folder, _, mut store) = new().await;
    let message = message("web", "one");
    let taken = store.handed(&message, EXPIRY_MAX, &LIMITS).await;
    assert_eq!(taken.unwrap(), Received::Accepted);
    assert_eq!(
        store
            .receive(&key(1), &key(3), &message, EXPIRY_MAX, &LIMITS)
            .await
            .unwrap(),
        Received::Refused(Refusal::BadSignature)
    );
}

#[tokio::test]
async fn a_message_for_another_machine_is_refused() {
    let (_folder, _, mut store) = new().await;
    let message = message("web", "one");
    assert_eq!(
        store
            .receive(&key(4), &key(2), &message, EXPIRY_MAX, &LIMITS)
            .await
            .unwrap(),
        Received::Refused(Refusal::BadSignature)
    );
    assert!(waiting(&mut store, "web").await.is_empty());
}

#[tokio::test]
async fn a_reply_ends_a_message_from_another_machine_also_when_it_goes_to_this_one() {
    let (_folder, _, mut store) = new().await;
    let message = message("web", "one");
    store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap();
    store.mailbox(&name("web"), Part::ALL).await.unwrap();
    let id = message.message().id;

    let reply = sign(
        1,
        Draft {
            in_reply_to: Some(id),
            ..draft("web", "db", "two")
        },
    );
    let answered = store.queue(&[reply], EXPIRY_MAX).await.unwrap();
    assert_eq!(answered, Some(Acked::Now));
    assert!(waiting(&mut store, "web").await.is_empty());
    let end = End::Acked;
    assert_eq!(
        store.receipts(&key(2), 10).await.unwrap(),
        [Receipt { id, end }]
    );
}

#[tokio::test]
async fn a_reply_ends_only_what_the_session_has_seen() {
    let (_folder, _, mut store) = new().await;
    let seen = message("web", "one");
    store.handed(&seen, EXPIRY_MAX, &LIMITS).await.unwrap();
    store.mailbox(&name("web"), Part::ALL).await.unwrap();
    // Another machine uses the same id later.
    let id = seen.message().id;
    let unseen = sign(
        3,
        Draft {
            id,
            ..draft("api", "web", "two")
        },
    );
    store.handed(&unseen, EXPIRY_MAX, &LIMITS).await.unwrap();

    let reply = sign(
        1,
        Draft {
            in_reply_to: Some(id),
            ..draft("web", "db", "three")
        },
    );
    store.queue(&[reply], EXPIRY_MAX).await.unwrap();
    assert_eq!(texts(&waiting(&mut store, "web").await), ["two"]);
}

#[tokio::test]
async fn of_two_listed_messages_with_one_id_a_reply_ends_the_one_from_where_it_goes() {
    let (_folder, _, mut store) = new().await;
    let real = message("web", "two");
    store.handed(&real, EXPIRY_MAX, &LIMITS).await.unwrap();
    let id = real.message().id;
    let copy = sign(
        3,
        Draft {
            id,
            ..draft("evil", "web", "tri")
        },
    );
    store.handed(&copy, EXPIRY_MAX, &LIMITS).await.unwrap();
    store.mailbox(&name("web"), Part::ALL).await.unwrap();

    let reply = Draft {
        in_reply_to: Some(id),
        to_machine: key(3),
        ..draft("web", "evil", "ans")
    };
    let answered = store.queue(&[sign(1, reply)], EXPIRY_MAX).await.unwrap();
    assert_eq!(answered, Some(Acked::Now));
    assert_eq!(texts(&waiting(&mut store, "web").await), ["two"]);
    assert_eq!(
        store.answered(&name("web"), id, &key(3)).await.unwrap(),
        Acked::Before
    );

    // To a machine that wrote neither, it ends neither.
    let reply = Draft {
        in_reply_to: Some(id),
        to_machine: key(1),
        ..draft("web", "db", "ans")
    };
    let answered = store.queue(&[sign(1, reply)], EXPIRY_MAX).await.unwrap();
    assert_eq!(answered, Some(Acked::Unknown));
    assert_eq!(texts(&waiting(&mut store, "web").await), ["two"]);
}

#[tokio::test]
async fn a_reply_asked_again_says_what_the_first_did_and_ends_nothing_more() {
    let (_folder, _, mut store) = new().await;
    let message = message("web", "one");
    store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap();
    let id = message.message().id;
    assert_eq!(
        store.answered(&name("web"), id, &key(1)).await.unwrap(),
        Acked::Unknown
    );
    store.mailbox(&name("web"), Part::ALL).await.unwrap();
    let reply = sign(
        1,
        Draft {
            in_reply_to: Some(id),
            ..draft("web", "db", "two")
        },
    );
    store.queue(&[reply], EXPIRY_MAX).await.unwrap();
    assert_eq!(
        store.answered(&name("web"), id, &key(1)).await.unwrap(),
        Acked::Before
    );
}

#[tokio::test]
async fn other_machines_fill_at_most_half_of_a_mailbox() {
    let (_folder, _, mut store) = new().await;
    let limits = Limits {
        message_bytes: 10,
        mailbox_messages: 4,
    };
    let mut take = async |machine, text| {
        let message = sign(machine, draft("api", "web", text));
        store.handed(&message, EXPIRY_MAX, &limits).await.unwrap()
    };
    // This machine's own messages do not count against the others' half.
    assert_eq!(take(1, "own").await, Received::Accepted);
    assert_eq!(take(2, "one").await, Received::Accepted);
    assert_eq!(take(3, "two").await, Received::Accepted);
    for machine in [2, 3] {
        assert_eq!(take(machine, "three").await, FULL);
    }
    // This machine's sessions still find room.
    assert_eq!(take(1, "four").await, Received::Accepted);
    assert_eq!(take(1, "five").await, FULL);
}

#[tokio::test]
async fn only_the_mailbox_itself_ends_a_message() {
    let (_folder, _, mut store) = new().await;
    let message = message("web", "one");
    store.handed(&message, EXPIRY_MAX, &LIMITS).await.unwrap();
    store
        .ack(&name("db"), &key(2), message.message().id)
        .await
        .unwrap();
    assert_eq!(waiting(&mut store, "web").await.len(), 1);
}

#[tokio::test]
async fn d05_a_mailbox_keeps_the_order() {
    let (_folder, path, mut store) = new().await;
    let sent = ["1", "2", "3"];
    for text in sent {
        store
            .handed(&message("web", text), EXPIRY_MAX, &LIMITS)
            .await
            .unwrap();
    }
    assert_eq!(texts(&waiting(&mut store, "web").await), sent);
    drop(store);
    assert_eq!(texts(&waiting(&mut open(&path).await, "web").await), sent);
}

#[tokio::test]
async fn a_full_mailbox_refuses_and_takes_more_once_it_has_room() {
    let (_folder, _, mut store) = new().await;
    let first = message("web", "1");
    for message in [&first, &message("web", "2"), &message("web", "3")] {
        assert_eq!(
            store.handed(message, EXPIRY_MAX, &LIMITS).await.unwrap(),
            Received::Accepted
        );
    }
    let fourth = message("web", "4");
    assert_eq!(
        store.handed(&fourth, EXPIRY_MAX, &LIMITS).await.unwrap(),
        FULL
    );
    assert_eq!(
        store
            .handed(&message("db", "1"), EXPIRY_MAX, &LIMITS)
            .await
            .unwrap(),
        Received::Accepted
    );

    store
        .ack(&name("web"), &key(2), first.message().id)
        .await
        .unwrap();
    assert_eq!(
        store.handed(&fourth, EXPIRY_MAX, &LIMITS).await.unwrap(),
        Received::Accepted
    );
    assert_eq!(texts(&waiting(&mut store, "web").await), ["2", "3", "4"]);
}

/// Bytes, not characters.
#[tokio::test]
async fn a_text_over_the_limit_is_refused() {
    let (_folder, _, mut store) = new().await;
    for (text, answer) in [
        ("1234567890", Received::Accepted),
        ("12345678901", Received::Refused(Refusal::TooLarge)),
        (
            "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}",
            Received::Refused(Refusal::TooLarge),
        ),
    ] {
        assert_eq!(
            store
                .handed(&message("web", text), EXPIRY_MAX, &LIMITS)
                .await
                .unwrap(),
            answer,
            "{text}"
        );
    }
    assert_eq!(waiting(&mut store, "web").await.len(), 1);
}

async fn held(store: &mut Store, of: &str, id: MessageId) -> Held {
    store.to_pass_on(&name(of), id).await.unwrap()
}

/// Only what the mailbox has listed, and only while it waits: its text is deleted when it ends.
#[tokio::test]
async fn a_message_is_passed_on_only_while_it_waits_in_the_mailbox_that_listed_it() {
    let (_folder, _, mut store) = new().await;
    let real = message("web", "two");
    let id = real.message().id;
    store.handed(&real, EXPIRY_MAX, &LIMITS).await.unwrap();
    assert_eq!(
        held(&mut store, "web", id).await,
        Held::Nowhere,
        "not listed yet"
    );
    store.mailbox(&name("web"), Part::ALL).await.unwrap();
    assert_eq!(
        held(&mut store, "web", id).await,
        Held::Waits(Box::new(real.message().clone()))
    );
    assert_eq!(
        held(&mut store, "db", id).await,
        Held::Nowhere,
        "another mailbox"
    );
    let other = MessageId::random();
    assert_eq!(
        store.to_pass_on(&name("web"), other).await.unwrap(),
        Held::Nowhere
    );

    // Another machine may use the same id: which one is meant cannot be known.
    let copy = sign(
        3,
        Draft {
            id,
            ..draft("evil", "web", "tri")
        },
    );
    store.handed(&copy, EXPIRY_MAX, &LIMITS).await.unwrap();
    store.mailbox(&name("web"), Part::ALL).await.unwrap();
    assert_eq!(held(&mut store, "web", id).await, Held::Several);

    store.ack(&name("web"), &key(3), id).await.unwrap();
    assert_eq!(
        held(&mut store, "web", id).await,
        Held::Waits(Box::new(real.message().clone()))
    );
    store.ack(&name("web"), &key(2), id).await.unwrap();
    assert_eq!(held(&mut store, "web", id).await, Held::Ended);
}

/// It may not have been listed yet. Then it counts as listed, and no other one does.
#[tokio::test]
async fn a_message_is_there_by_its_id_until_it_ends_and_only_in_its_mailbox() {
    let (_folder, _, mut store) = new().await;
    let (one, two) = (message("web", "one"), message("web", "two"));
    let id = two.message().id;
    for it in [&one, &two] {
        store.handed(it, EXPIRY_MAX, &LIMITS).await.unwrap();
    }
    let web = name("web");
    assert_eq!(store.with_id(&name("db"), id).await.unwrap(), None);
    assert_eq!(
        store.with_id(&web, MessageId::random()).await.unwrap(),
        None
    );
    for seen in [false, true] {
        let got = store.with_id(&web, id).await.unwrap().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!((&got[0].message, got[0].seen), (two.message(), seen));
    }
    let page = store.mailbox(&web, Part::ALL).await.unwrap();
    let seen: Vec<_> = page.messages.iter().map(|it| it.seen).collect();
    assert_eq!(seen, [false, true]);
    assert_eq!(
        page.messages[1].position,
        store.with_id(&web, id).await.unwrap().unwrap()[0].position
    );

    // Another machine may use the same id: both are meant.
    let copy = Draft {
        id,
        ..draft("evil", "web", "tri")
    };
    store
        .handed(&sign(3, copy), EXPIRY_MAX, &LIMITS)
        .await
        .unwrap();
    assert_eq!(store.with_id(&web, id).await.unwrap().unwrap().len(), 2);
    store.ack(&web, &key(2), id).await.unwrap();
    let left = store.with_id(&web, id).await.unwrap().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].message.text, Text::from("tri"));
    store.ack(&web, &key(3), id).await.unwrap();
    assert_eq!(store.with_id(&web, id).await.unwrap(), Some(Vec::new()));
}

/// A forward with a short comment may hold a long chain: a page counts all of it, or one list could
/// bring many times what a page allows.
#[tokio::test]
async fn a_page_counts_the_whole_chain_of_each_forward() {
    let (_folder, _, mut store) = new().await;
    for _ in 0..2 {
        // Machine 3 wrote to machine 2, which passes it on here.
        let written = Draft {
            to_machine: key(2),
            ..draft("db", "api", "12345")
        };
        let held = sign(3, written).into_message();
        let forward = SigningKey::from_bytes(&[2; 32]).forward(draft("api", "web", "1"), held);
        let got = store.handed(&forward, EXPIRY_MAX, &LIMITS).await.unwrap();
        assert_eq!(got, Received::Accepted);
    }
    let part = Part {
        after: 0,
        at_most: 10,
        bytes: 10,
    };
    let page = store.mailbox(&name("web"), part).await.unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.more, 1);
}

/// What could not fit in a frame is not kept, however short its own text.
#[tokio::test]
async fn a_chain_longer_than_any_text_is_not_kept() {
    let (_folder, _, mut store) = new().await;
    let long = "x".repeat(TEXT_MAX);
    let held = sign(2, draft("db", "api", &long)).into_message();
    let forward = SigningKey::from_bytes(&[1; 32]).forward(draft("api", "web", "1"), held);
    let kept = store.queue(&[forward], EXPIRY_MAX).await;
    assert!(matches!(kept, Err(StoreError::TooLong)), "{kept:?}");
}
