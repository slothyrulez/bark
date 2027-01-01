use std::path::{Path, PathBuf};
use std::pin::pin;
use std::slice::from_ref;
use std::task::{Context, Poll, Waker};

use bark_proto::{
    Draft, EXPIRY_MAX, End, MachineKey, Message, MessageId, Refusal, SessionName, SigningKey,
    TEXT_MAX, Text, Verified,
};
use bark_store::{Acked, Notice, Offer, Receipt, Sent, Store, StoreError, StoreKey};
use tempfile::TempDir;

struct Outbox {
    store: Store,
    path: PathBuf,
    _folder: TempDir,
}

impl Outbox {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let mut store = open(&path).await;
        for mailbox in ["/api", "/db"] {
            store.enter(Path::new(mailbox), None).await.unwrap();
        }
        Self {
            store,
            path,
            _folder: folder,
        }
    }

    /// As after a restart.
    async fn reopen(self) -> Self {
        let Self {
            store,
            path,
            _folder,
        } = self;
        drop(store);
        Self {
            store: open(&path).await,
            path,
            _folder,
        }
    }

    async fn queue(&mut self, to: &MachineKey, text: &str) -> Message {
        let message = message(to, text);
        self.store
            .queue(from_ref(&message), EXPIRY_MAX)
            .await
            .unwrap();
        message.into_message()
    }

    async fn texts(&self, to: &MachineKey) -> Vec<String> {
        let queued = self.store.queued(to).await.unwrap();
        queued
            .iter()
            .map(|message| message.text.as_str().to_owned())
            .collect()
    }
}

async fn open(path: &std::path::Path) -> Store {
    Store::open(path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap()
}

fn machine(number: u8) -> MachineKey {
    SigningKey::from_bytes(&[number; 32]).machine_key()
}

fn api() -> SessionName {
    "api".parse().unwrap()
}

fn message(to: &MachineKey, text: &str) -> Verified {
    SigningKey::from_bytes(&[1; 32]).sign(draft(to, text))
}

fn draft(to: &MachineKey, text: &str) -> Draft {
    Draft {
        id: MessageId::random(),
        from: api(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine: *to,
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from(text),
    }
}

const PERMANENT: [Refusal; 3] = [
    Refusal::UnknownRecipient,
    Refusal::TooLarge,
    Refusal::BadSignature,
];

#[tokio::test]
async fn d01_only_accepted_removes_a_message() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let message = outbox.queue(&nook, "one").await;
    for _ in 0..3 {
        assert_eq!(
            outbox.store.queued(&nook).await.unwrap(),
            std::slice::from_ref(&message),
            "offered again"
        );
        outbox = outbox.reopen().await;
    }
    assert_eq!(
        outbox.store.sent(message.id).await.unwrap(),
        Some(Sent::Queued)
    );

    outbox.store.accepted(&nook, message.id).await.unwrap();
    for _ in 0..2 {
        assert_eq!(outbox.store.queued(&nook).await.unwrap(), []);
        assert_eq!(
            outbox.store.sent(message.id).await.unwrap(),
            Some(Sent::Delivered)
        );
        outbox = outbox.reopen().await;
    }
}

/// A paired machine may be hostile. It answers for its own messages only.
#[tokio::test]
async fn d01_only_the_machine_it_is_for_can_answer() {
    let mut outbox = Outbox::new().await;
    let (nook, other) = (machine(2), machine(3));
    let message = outbox.queue(&nook, "one").await;
    outbox.store.accepted(&other, message.id).await.unwrap();
    outbox
        .store
        .refused(&other, message.id, Refusal::TooLarge)
        .await
        .unwrap();
    assert_eq!(outbox.store.queued(&nook).await.unwrap(), [message]);
    assert_eq!(
        outbox
            .store
            .notices(&api(), usize::MAX)
            .await
            .unwrap()
            .notices,
        []
    );
}

#[tokio::test]
async fn d03_a_retryable_refusal_keeps_the_message_queued() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let message = outbox.queue(&nook, "one").await;
    outbox
        .store
        .refused(&nook, message.id, Refusal::MailboxFull)
        .await
        .unwrap();
    assert_eq!(
        outbox.store.sent(message.id).await.unwrap(),
        Some(Sent::Queued)
    );
    assert_eq!(outbox.store.queued(&nook).await.unwrap(), [message]);
    assert_eq!(
        outbox
            .store
            .notices(&api(), usize::MAX)
            .await
            .unwrap()
            .notices,
        []
    );
}

#[tokio::test]
async fn d03_a_permanent_refusal_ends_the_message_with_one_notice() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let mut expected = Vec::new();
    for reason in PERMANENT {
        let id = outbox.queue(&nook, "one").await.id;
        // The answer may come twice, when the first one was lost on the way.
        for _ in 0..2 {
            outbox.store.refused(&nook, id, reason).await.unwrap();
        }
        expected.push(Notice {
            id,
            to: "web".parse().unwrap(),
            to_machine: nook,
            end: End::Refused,
            reason: Some(reason.into()),
            delivered: false,
        });
        assert_eq!(outbox.store.sent(id).await.unwrap(), Some(Sent::Refused));
    }
    let mut outbox = outbox.reopen().await;
    assert_eq!(outbox.store.queued(&nook).await.unwrap(), []);
    assert_eq!(
        outbox
            .store
            .notices(&api(), usize::MAX)
            .await
            .unwrap()
            .notices,
        expected
    );
    let web = "web".parse().unwrap();
    assert_eq!(
        outbox
            .store
            .notices(&web, usize::MAX)
            .await
            .unwrap()
            .notices,
        [],
        "the sender's only"
    );
}

/// A message has one end, whatever a confused or hostile machine answers later.
#[tokio::test]
async fn a_late_answer_changes_nothing() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let [accepted, refused] = [
        outbox.queue(&nook, "one").await.id,
        outbox.queue(&nook, "two").await.id,
    ];
    outbox.store.accepted(&nook, accepted).await.unwrap();
    outbox
        .store
        .refused(&nook, refused, Refusal::TooLarge)
        .await
        .unwrap();

    outbox
        .store
        .refused(&nook, accepted, Refusal::TooLarge)
        .await
        .unwrap();
    outbox.store.accepted(&nook, refused).await.unwrap();
    assert_eq!(
        outbox.store.sent(accepted).await.unwrap(),
        Some(Sent::Delivered)
    );
    assert_eq!(
        outbox.store.sent(refused).await.unwrap(),
        Some(Sent::Refused)
    );
    assert_eq!(
        outbox
            .store
            .notices(&api(), usize::MAX)
            .await
            .unwrap()
            .notices
            .len(),
        1
    );
}

#[tokio::test]
async fn an_answer_about_an_unknown_message_is_harmless() {
    let mut outbox = Outbox::new().await;
    let (nook, id) = (machine(2), MessageId::random());
    outbox.store.accepted(&nook, id).await.unwrap();
    outbox
        .store
        .refused(&nook, id, Refusal::TooLarge)
        .await
        .unwrap();
    assert_eq!(outbox.store.sent(id).await.unwrap(), None);
    assert_eq!(
        outbox
            .store
            .notices(&api(), usize::MAX)
            .await
            .unwrap()
            .notices,
        []
    );
}

#[tokio::test]
async fn d07_a_failed_send_stores_nothing() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let message = message(&nook, "one");
    outbox
        .store
        .queue(from_ref(&message), EXPIRY_MAX)
        .await
        .unwrap();
    assert!(
        outbox
            .store
            .queue(from_ref(&message), EXPIRY_MAX)
            .await
            .is_err(),
        "the same id again"
    );
    assert_eq!(outbox.texts(&nook).await, ["one"]);
    outbox.queue(&nook, "two").await;
    assert_eq!(outbox.texts(&nook).await, ["one", "two"]);
}

#[tokio::test]
async fn after_a_restart_the_order_is_the_same() {
    let mut outbox = Outbox::new().await;
    let (nook, other) = (machine(2), machine(3));
    let texts: Vec<_> = (0..20).map(|number| number.to_string()).collect();
    let mut ids = Vec::new();
    for text in &texts {
        ids.push(outbox.queue(&nook, text).await.id);
        outbox.queue(&other, "for another machine").await;
    }
    assert_eq!(outbox.texts(&nook).await, texts);
    let mut outbox = outbox.reopen().await;
    assert_eq!(outbox.texts(&nook).await, texts);

    outbox.store.accepted(&nook, ids[19]).await.unwrap();
    let mut outbox = outbox.reopen().await;
    outbox.queue(&nook, "20").await;
    let left: Vec<_> = (0..21)
        .filter(|number| *number != 19)
        .map(|number| number.to_string())
        .collect();
    assert_eq!(outbox.texts(&nook).await, left);
}

/// Polls `work` at most `times` times and then drops it, as when a call is cancelled. Says whether
/// it was finished.
fn cancel_after(times: usize, work: impl Future) -> bool {
    let mut work = pin!(work);
    let mut context = Context::from_waker(Waker::noop());
    (0..times).any(|_| matches!(work.as_mut().poll(&mut context), Poll::Ready(_)))
}

/// Turso 0.8.4 finishes each call without a pause, so today a call runs whole or not at all. This
/// tries every pause that a later version may have.
#[tokio::test]
async fn d07_a_cancelled_call_leaves_nothing_half_done() {
    let nook = machine(2);
    for times in 0.. {
        let mut outbox = Outbox::new().await;
        let kept = outbox.queue(&nook, "kept").await;
        let message = message(&nook, "one");
        let queued = cancel_after(times, outbox.store.queue(from_ref(&message), EXPIRY_MAX));
        let refused = cancel_after(
            times,
            outbox.store.refused(&nook, kept.id, Refusal::TooLarge),
        );

        // The store goes on working, and nothing of what was cancelled appears later.
        outbox.queue(&nook, "next").await;
        let mut outbox = outbox.reopen().await;
        let ended = outbox.store.sent(kept.id).await.unwrap() == Some(Sent::Refused);
        assert_eq!(
            outbox
                .store
                .notices(&api(), usize::MAX)
                .await
                .unwrap()
                .notices
                .len(),
            usize::from(ended)
        );
        let texts = outbox.texts(&nook).await;
        let expected = [
            (!ended).then_some("kept"),
            queued.then_some("one"),
            Some("next"),
        ];
        assert_eq!(
            texts,
            expected.into_iter().flatten().collect::<Vec<_>>(),
            "after {times}"
        );
        assert!(ended || !refused);
        if queued && refused {
            break;
        }
    }
}

fn between(from: &str, to: &str, text: &str) -> Verified {
    let mut draft = draft(&machine(2), text);
    draft.from = from.parse().unwrap();
    draft.to = to.parse().unwrap();
    SigningKey::from_bytes(&[1; 32]).sign(draft)
}

async fn offered(outbox: &Outbox, at_most: u32) -> Vec<String> {
    let offered = outbox.store.offered(&machine(2), at_most).await.unwrap();
    offered
        .iter()
        .map(|offer| offer.message.text.as_str().to_owned())
        .collect()
}

/// The next one of a queue is offered only after the answer to the one before it. Otherwise a
/// mailbox that gets room in between would take them in the wrong order.
#[tokio::test]
async fn d05_order_holds_for_each_sender_and_mailbox() {
    let mut outbox = Outbox::new().await;
    let mut ids = Vec::new();
    for (from, to, text) in [
        ("api", "web", "a1"),
        ("api", "web", "a2"),
        ("db", "web", "b1"),
        ("api", "ci", "c1"),
        ("api", "web", "a3"),
    ] {
        let message = between(from, to, text);
        outbox
            .store
            .queue(from_ref(&message), EXPIRY_MAX)
            .await
            .unwrap();
        ids.push(message.message().id);
    }
    let nook = machine(2);
    assert_eq!(offered(&outbox, 10).await, ["a1", "b1", "c1"]);
    outbox.store.accepted(&nook, ids[0]).await.unwrap();
    assert_eq!(offered(&outbox, 10).await, ["a2", "b1", "c1"]);
    outbox
        .store
        .refused(&nook, ids[1], Refusal::TooLarge)
        .await
        .unwrap();
    outbox = outbox.reopen().await;
    assert_eq!(offered(&outbox, 10).await, ["b1", "c1", "a3"]);
    let other = outbox.store.offered(&machine(3), 10).await.unwrap();
    assert_eq!(other, [], "for another machine");
}

#[tokio::test]
async fn d05_a_full_mailbox_blocks_only_its_own_queue() {
    let mut outbox = Outbox::new().await;
    let full = between("api", "full", "f1");
    outbox
        .store
        .queue(from_ref(&full), EXPIRY_MAX)
        .await
        .unwrap();
    outbox
        .store
        .queue(from_ref(&between("api", "full", "f2")), EXPIRY_MAX)
        .await
        .unwrap();
    outbox
        .store
        .queue(from_ref(&between("api", "web", "w1")), EXPIRY_MAX)
        .await
        .unwrap();
    let nook = machine(2);
    assert_eq!(offered(&outbox, 1).await, ["f1"]);
    for _ in 0..3 {
        outbox
            .store
            .refused(&nook, full.message().id, Refusal::MailboxFull)
            .await
            .unwrap();
        assert_eq!(offered(&outbox, 1).await, ["w1"], "the others go first");
        assert_eq!(
            offered(&outbox, 10).await,
            ["w1", "f1"],
            "and it is tried again"
        );
        outbox = outbox.reopen().await;
    }
}

/// Under a load that never ends, the others must not keep a queue waiting for ever.
#[tokio::test]
async fn d05_a_mailbox_that_was_full_gets_its_turn_again() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let full = between("api", "full", "f1");
    outbox
        .store
        .queue(from_ref(&full), EXPIRY_MAX)
        .await
        .unwrap();
    let busy = ["web", "ci", "db"];
    for to in busy {
        let message = between("api", to, to);
        outbox
            .store
            .queue(from_ref(&message), EXPIRY_MAX)
            .await
            .unwrap();
    }
    let id = full.message().id;
    let refused = outbox.store.refused(&nook, id, Refusal::MailboxFull);
    refused.await.unwrap();
    for _round in 0..5 {
        for Offer { message, .. } in outbox.store.offered(&nook, 2).await.unwrap() {
            if message.id == id {
                return;
            }
            outbox.store.accepted(&nook, message.id).await.unwrap();
        }
        for to in busy {
            let message = between("api", to, to);
            outbox
                .store
                .queue(from_ref(&message), EXPIRY_MAX)
                .await
                .unwrap();
        }
    }
    panic!("never offered again");
}

/// It may not fit in a frame, and would then block its queue for ever.
#[tokio::test]
async fn a_text_that_can_never_be_sent_is_not_queued() {
    let mut outbox = Outbox::new().await;
    let here = machine(2);
    let longest = message(&here, &"x".repeat(TEXT_MAX));
    outbox
        .store
        .queue(from_ref(&longest), EXPIRY_MAX)
        .await
        .unwrap();
    let longer = message(&here, &"x".repeat(TEXT_MAX + 1));
    let error = outbox
        .store
        .queue(from_ref(&longer), EXPIRY_MAX)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::TooLong), "{error}");
    assert_eq!(outbox.store.queued(&here).await.unwrap().len(), 1);
}

#[tokio::test]
async fn d04_load_slows_the_sender_and_drops_nothing() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let sent: Vec<_> = (0..50).map(|number| format!("{number:02}")).collect();
    for (number, text) in sent.iter().enumerate() {
        let to = format!("web-{}", number % 10);
        outbox
            .store
            .queue(from_ref(&between("api", &to, text)), EXPIRY_MAX)
            .await
            .unwrap();
    }
    let mut arrived = Vec::new();
    loop {
        let offered = outbox.store.offered(&nook, 4).await.unwrap();
        assert!(offered.len() <= 4, "{} wait for an answer", offered.len());
        if offered.is_empty() {
            break;
        }
        for Offer { message, .. } in offered {
            outbox.store.accepted(&nook, message.id).await.unwrap();
            arrived.push(message.text.as_str().to_owned());
        }
    }
    arrived.sort();
    assert_eq!(arrived, sent);
}

/// A session may not see an answer, so only its own word ends a notice.
#[tokio::test]
async fn d11_a_notice_is_repeated_until_its_session_knows() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let mut ids = Vec::new();
    for text in ["one", "two", "three"] {
        ids.push(outbox.queue(&nook, text).await.id);
    }
    for id in &ids[..2] {
        let reason = Refusal::UnknownRecipient;
        outbox.store.refused(&nook, *id, reason).await.unwrap();
    }
    let told = async |outbox: &mut Outbox, by: &str, id| {
        outbox.store.told(&by.parse().unwrap(), id).await.unwrap()
    };
    // Another machine can send a message with the same id, and have that acknowledged.
    assert_eq!(
        told(&mut outbox, "api", ids[0]).await,
        Acked::Unknown,
        "not shown yet"
    );
    let left = async |outbox: &Outbox| {
        let unread = outbox.store.unread(&api()).await.unwrap();
        (unread.notices, unread.listed)
    };
    assert_eq!(left(&outbox).await, (2, 0));
    // The answer to `send` shows it too, and nobody has to be reminded of that.
    outbox.store.fate(&api(), ids[0]).await.unwrap();
    assert_eq!(left(&outbox).await, (1, 0));
    assert_eq!(shown(&mut outbox, usize::MAX).await, (ids[..2].to_vec(), 0));
    assert_eq!(left(&outbox).await, (0, 2));
    assert_eq!(shown(&mut outbox, usize::MAX).await, (ids[..2].to_vec(), 0));
    assert_eq!(
        told(&mut outbox, "db", ids[0]).await,
        Acked::Unknown,
        "not its own"
    );
    assert_eq!(
        told(&mut outbox, "api", ids[2]).await,
        Acked::Unknown,
        "not ended"
    );
    assert_eq!(told(&mut outbox, "api", ids[0]).await, Acked::Now);
    assert_eq!(left(&outbox).await, (0, 1));
    assert_eq!(told(&mut outbox, "api", ids[0]).await, Acked::Before);
    let mut outbox = outbox.reopen().await;
    assert_eq!(shown(&mut outbox, usize::MAX).await, (vec![ids[1]], 0));
    assert_eq!(
        outbox.store.sent(ids[0]).await.unwrap(),
        Some(Sent::Refused)
    );
}

/// The ids of the notices for `api`, and how many there are after them.
async fn shown(outbox: &mut Outbox, at_most: usize) -> (Vec<MessageId>, usize) {
    let page = outbox.store.notices(&api(), at_most).await.unwrap();
    (
        page.notices.iter().map(|notice| notice.id).collect(),
        page.more,
    )
}

#[tokio::test]
async fn many_notices_are_shown_in_parts() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let mut ids = Vec::new();
    for text in ["1", "2", "3"] {
        let id = outbox.queue(&nook, text).await.id;
        outbox
            .store
            .refused(&nook, id, Refusal::TooLarge)
            .await
            .unwrap();
        ids.push(id);
    }
    assert_eq!(shown(&mut outbox, 2).await, (ids[..2].to_vec(), 1));
    assert_eq!(
        outbox.store.told(&api(), ids[2]).await.unwrap(),
        Acked::Unknown
    );
    for id in &ids[..2] {
        assert_eq!(outbox.store.told(&api(), *id).await.unwrap(), Acked::Now);
    }
    assert_eq!(shown(&mut outbox, 2).await, (vec![ids[2]], 0));
}

#[tokio::test]
async fn several_messages_are_kept_all_or_none() {
    let mut outbox = Outbox::new().await;
    let (one, two) = (between("api", "web", "1"), between("api", "db", "2"));
    let twice = [one.clone(), two.clone(), one.clone()];
    outbox.store.queue(&twice, EXPIRY_MAX).await.unwrap_err();
    let here = one.message().to_machine;
    assert_eq!(outbox.store.queued(&here).await.unwrap(), []);
    outbox.store.queue(&twice[..2], EXPIRY_MAX).await.unwrap();
    assert_eq!(outbox.store.queued(&here).await.unwrap().len(), 2);
}

/// So that the same broadcast, sent again, goes to the same sessions and to no others.
#[tokio::test]
async fn the_copies_of_a_broadcast_are_found_again() {
    let mut outbox = Outbox::new().await;
    let (one, two) = (between("api", "web", "1"), between("api", "db", "1"));
    let id = MessageId::random();
    let twice = [one.clone(), two.clone(), one.clone()];
    let kept = outbox.store.queue_copies(id, &twice, EXPIRY_MAX).await;
    kept.unwrap_err();
    assert_eq!(outbox.store.copies(&api(), id).await.unwrap(), []);

    let kept = outbox.store.queue_copies(id, &twice[..2], EXPIRY_MAX).await;
    kept.unwrap();
    outbox.queue(&machine(2), "something else").await;
    let expected = [&one, &two].map(|copy| {
        let copy = copy.message();
        (copy.to_machine, copy.to.clone(), copy.id)
    });
    let (here, first) = (one.message().to_machine, one.message().id);
    outbox.store.accepted(&here, first).await.unwrap();
    let end = Receipt {
        id: first,
        end: End::Acked,
    };
    outbox.store.ended(&here, end).await.unwrap();
    for _ in 0..2 {
        assert_eq!(outbox.store.copies(&api(), id).await.unwrap(), expected);
        outbox = outbox.reopen().await;
    }
    let db = "db".parse().unwrap();
    assert_eq!(outbox.store.copies(&db, id).await.unwrap(), []);
    let other = MessageId::random();
    assert_eq!(outbox.store.copies(&api(), other).await.unwrap(), []);
}

#[tokio::test]
async fn a_session_can_ask_only_for_the_fate_of_its_own_messages() {
    let mut outbox = Outbox::new().await;
    let nook = machine(2);
    let id = outbox.queue(&nook, "one").await.id;
    let fate =
        async |outbox: &mut Outbox, of: SessionName, id| outbox.store.fate(&of, id).await.unwrap();
    assert_eq!(
        fate(&mut outbox, api(), id).await,
        Some((Sent::Queued, None))
    );
    assert_eq!(fate(&mut outbox, "db".parse().unwrap(), id).await, None);
    assert_eq!(fate(&mut outbox, api(), MessageId::random()).await, None);
    let reason = Refusal::UnknownRecipient;
    outbox.store.refused(&nook, id, reason).await.unwrap();
    assert_eq!(
        fate(&mut outbox, api(), id).await,
        Some((Sent::Refused, Some(reason.into())))
    );
    // The answer showed it, so it is not news any more. But the answer may have been lost.
    let page = outbox.store.notices(&api(), 9).await.unwrap();
    assert_eq!(page.notices.len(), 1);
    assert_eq!(outbox.store.told(&api(), id).await.unwrap(), Acked::Now);
}

/// Its own mailbox, or the one before it, was not taken for now.
#[tokio::test]
async fn a_session_hears_why_its_message_waits() {
    let mut outbox = Outbox::new().await;
    let (nook, other) = (machine(2), machine(3));
    let mut queue = Vec::new();
    for _ in 0..3 {
        queue.push(outbox.queue(&nook, "one").await.id);
    }
    let elsewhere = outbox.queue(&other, "one").await.id;
    let db = between("api", "db", "one");
    outbox.store.queue(from_ref(&db), EXPIRY_MAX).await.unwrap();
    let theirs = between("db", "web", "one");
    outbox
        .store
        .queue(from_ref(&theirs), EXPIRY_MAX)
        .await
        .unwrap();
    let full = Refusal::MailboxFull;
    let fate = async |outbox: &mut Outbox, of: &str, id| {
        let of = of.parse().unwrap();
        outbox.store.fate(&of, id).await.unwrap().unwrap()
    };

    outbox.store.refused(&nook, queue[0], full).await.unwrap();
    for id in &queue {
        let waits = (Sent::Queued, Some(full.into()));
        assert_eq!(fate(&mut outbox, "api", *id).await, waits);
    }
    for (of, id) in [
        ("api", elsewhere),
        ("api", db.message().id),
        ("db", theirs.message().id),
    ] {
        let waits = (Sent::Queued, None);
        assert_eq!(fate(&mut outbox, of, id).await, waits, "another queue");
    }

    outbox.store.accepted(&nook, queue[0]).await.unwrap();
    assert_eq!(
        fate(&mut outbox, "api", queue[0]).await,
        (Sent::Delivered, None)
    );
    assert_eq!(
        fate(&mut outbox, "api", queue[1]).await,
        (Sent::Queued, None)
    );
    outbox.store.refused(&nook, queue[1], full).await.unwrap();
    assert_eq!(
        fate(&mut outbox, "api", queue[0]).await,
        (Sent::Delivered, None),
        "the ones after it do not matter to it"
    );
}
