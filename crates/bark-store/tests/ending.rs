mod common;

use common::Handed;
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{
    Draft, EXPIRY_MAX, End, MachineKey, MessageId, Refusal, SessionName, SigningKey, Text, Verified,
};
use bark_store::{
    Acked, Limits, Notice, Part, Receipt, Received, Sent, Store, StoreError, StoreKey,
};
use tempfile::TempDir;
use turso::{Builder, EncryptionOpts};

const LIMITS: Limits = Limits {
    message_bytes: 100,
    // Messages from another machine fill at most 2.
    mailbox_messages: 4,
};
const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// One machine with its own idea of the time.
struct Machine {
    store: Store,
    key: SigningKey,
    time: Arc<Mutex<SystemTime>>,
    path: PathBuf,
    _folder: TempDir,
}

impl Machine {
    /// Each machine's clock is years away from the others'.
    async fn new(number: u8) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let start = SystemTime::UNIX_EPOCH + DAY * 1000 * u32::from(number);
        let time = Arc::new(Mutex::new(start));
        let mut store = open(&path, &time).await;
        for mailbox in ["/api", "/web"] {
            store.enter(Path::new(mailbox), None).await.unwrap();
        }
        Self {
            store,
            key: SigningKey::from_bytes(&[number; 32]),
            time,
            path,
            _folder: folder,
        }
    }

    /// As after a restart. `meanwhile` runs while the database is closed.
    async fn restart<T>(self, meanwhile: impl AsyncFnOnce(&Path) -> T) -> (Self, T) {
        let Self {
            store,
            key,
            time,
            path,
            _folder,
        } = self;
        drop(store);
        let result = meanwhile(&path).await;
        let store = open(&path, &time).await;
        let machine = Self {
            store,
            key,
            time,
            path,
            _folder,
        };
        (machine, result)
    }

    async fn reopen(self) -> Self {
        self.restart(async |_| ()).await.0
    }

    fn wait(&self, time: Duration) {
        *self.time.lock().unwrap() += time;
    }

    fn key(&self) -> MachineKey {
        self.key.machine_key()
    }

    /// From `api` here to `web` there.
    fn message(&self, to: &Self) -> Verified {
        self.key.sign(self.draft(to))
    }

    fn draft(&self, to: &Self) -> Draft {
        Draft {
            id: MessageId::random(),
            from: api(),
            from_id: None,
            to: web(),
            to_machine: to.key(),
            in_reply_to: None,
            depth: 0,
            broadcast: None,
            no_hurry: false,
            sent_at_ms: 0,
            content_type: None,
            text: Text::from("hello"),
        }
    }

    async fn queue(&mut self, to: &Self, time: Duration) -> Verified {
        self.queue_between((api(), web()), to, time).await
    }

    async fn queue_between(
        &mut self,
        (from, mailbox): (SessionName, SessionName),
        to: &Self,
        time: Duration,
    ) -> Verified {
        let mut draft = self.draft(to);
        (draft.from, draft.to) = (from, mailbox);
        let message = self.key.sign(draft);
        self.store.queue(from_ref(&message), time).await.unwrap();
        message
    }

    async fn handed(&mut self, message: &Verified, time: Duration) -> Received {
        let received = self.store.handed(message, time, &LIMITS);
        received.await.unwrap()
    }

    /// By `web`, which a message from `from` is for.
    async fn ack(&mut self, from: &Self, message: &Verified) -> Acked {
        let (by, from) = (web(), from.key());
        self.store.ack(&by, &from, id(message)).await.unwrap()
    }

    async fn sent(&self, message: &Verified) -> Option<Sent> {
        self.store.sent(message.message().id).await.unwrap()
    }

    async fn notices(&mut self) -> Vec<Notice> {
        self.notices_of(&api()).await
    }

    async fn notices_of(&mut self, session: &SessionName) -> Vec<Notice> {
        let notices = self.store.notices(session, usize::MAX);
        notices.await.unwrap().notices
    }

    async fn receipts(&self, to: &Self) -> Vec<Receipt> {
        self.store.receipts(&to.key(), 10).await.unwrap()
    }

    async fn waiting(&mut self) -> usize {
        self.store
            .mailbox(&web(), Part::ALL)
            .await
            .unwrap()
            .messages
            .len()
    }

    /// How many rows there are in a table, and how many of them still hold a text.
    async fn rows(self, table: &str) -> (Self, (i64, i64)) {
        let sql = format!("SELECT count(*), count(message) FROM {table}");
        self.restart(async |path| {
            let options = EncryptionOpts {
                cipher: "aes256gcm".into(),
                hexkey: "07".repeat(32),
            };
            let builder = Builder::new_local(path.to_str().unwrap())
                .experimental_encryption(true)
                .with_encryption(options);
            let database = builder.build().await.unwrap();
            let connection = database.connect().unwrap();
            let mut rows = connection.query(sql, ()).await.unwrap();
            let row = rows.next().await.unwrap().unwrap();
            (row.get(0).unwrap(), row.get(1).unwrap())
        })
        .await
    }
}

async fn open(path: &Path, time: &Arc<Mutex<SystemTime>>) -> Store {
    let time = Arc::clone(time);
    Store::open(path, &StoreKey::from_bytes(&[7; 32]))
        .await
        .unwrap()
        .with_clock(move || *time.lock().unwrap())
}

fn api() -> SessionName {
    "api".parse().unwrap()
}

fn web() -> SessionName {
    "web".parse().unwrap()
}

fn id(message: &Verified) -> MessageId {
    message.message().id
}

fn expired(message: &Verified) -> Notice {
    Notice {
        id: id(message),
        to: message.message().to.clone(),
        to_machine: message.message().to_machine,
        end: End::Expired,
        reason: None,
        delivered: false,
    }
}

/// From queued to the receipt, with both machines: how each end looks at the sender.
#[tokio::test]
async fn d10_the_sender_sees_how_its_message_ended() {
    for (end, sent) in [(End::Acked, Sent::Acked), (End::Expired, Sent::Expired)] {
        let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
        let message = here.queue(&there, HOUR).await;
        assert_eq!(here.sent(&message).await, Some(Sent::Queued));
        assert_eq!(there.handed(&message, HOUR).await, Received::Accepted);
        here.store
            .accepted(&there.key(), id(&message))
            .await
            .unwrap();
        assert_eq!(here.sent(&message).await, Some(Sent::Delivered));
        assert_eq!(there.receipts(&here).await, [], "it has not ended yet");

        if end == End::Acked {
            assert_eq!(there.ack(&here, &message).await, Acked::Now);
        } else {
            there.wait(HOUR);
            there.store.sweep().await.unwrap();
        }
        let receipt = Receipt {
            id: id(&message),
            end,
        };
        assert_eq!(there.receipts(&here).await, [receipt]);
        here.store.ended(&there.key(), receipt).await.unwrap();
        assert_eq!(here.sent(&message).await, Some(sent));
    }
}

#[tokio::test]
async fn d10_an_end_is_never_left() {
    let there = Machine::new(2).await;
    let by = there.key();
    for (end, sent) in [
        (End::Acked, Sent::Acked),
        (End::Refused, Sent::Refused),
        (End::Expired, Sent::Expired),
    ] {
        let mut here = Machine::new(1).await;
        let message = here.queue(&there, HOUR).await;
        let id = id(&message);
        here.store.ended(&by, Receipt { id, end }).await.unwrap();
        let notices = here.notices().await;
        for other in [End::Acked, End::Refused, End::Expired] {
            let receipt = Receipt { id, end: other };
            here.store.ended(&by, receipt).await.unwrap();
        }
        here.store.accepted(&by, id).await.unwrap();
        here.store
            .refused(&by, id, Refusal::TooLarge)
            .await
            .unwrap();
        here.wait(HOUR);
        here.store.sweep().await.unwrap();
        assert_eq!(here.sent(&message).await, Some(sent));
        assert_eq!(here.notices().await, notices);
    }
}

#[tokio::test]
async fn d10_a_received_message_never_leaves_its_end() {
    let here = Machine::new(1).await;
    for acked in [true, false] {
        let mut there = Machine::new(2).await;
        let message = here.message(&there);
        there.handed(&message, HOUR).await;
        if acked {
            there.ack(&here, &message).await;
        }
        there.wait(HOUR);
        there.store.sweep().await.unwrap();
        assert_eq!(there.ack(&here, &message).await, Acked::Before);
        let end = if acked { End::Acked } else { End::Expired };
        let receipt = Receipt {
            id: id(&message),
            end,
        };
        assert_eq!(there.receipts(&here).await, [receipt]);
    }
}

/// Anyone else could end a message that is still on its way.
#[tokio::test]
async fn only_the_machine_a_message_is_for_says_how_it_ended() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.queue(&there, HOUR).await;
    let receipt = Receipt {
        id: id(&message),
        end: End::Acked,
    };
    let other = Machine::new(3).await.key();
    here.store.ended(&other, receipt).await.unwrap();
    assert_eq!(here.sent(&message).await, Some(Sent::Queued));
}

#[tokio::test]
async fn d11_an_end_without_a_reader_gives_one_notice() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let mut expected = Vec::new();
    for (end, notice) in [
        (End::Acked, false),
        (End::Refused, true),
        (End::Expired, true),
    ] {
        let message = here.queue(&there, HOUR).await;
        let receipt = Receipt {
            id: id(&message),
            end,
        };
        for _ in 0..2 {
            here.store.ended(&there.key(), receipt).await.unwrap();
        }
        if notice {
            expected.push(Notice {
                id: receipt.id,
                to: web(),
                to_machine: there.key(),
                end,
                reason: None,
                delivered: false,
            });
        }
    }
    assert_eq!(here.notices().await, expected);
    here = here.reopen().await;
    assert_eq!(here.notices().await, expected);
}

/// Its sender asked nobody in particular, and there may be many: one for each session of a machine that
/// is not paired any more.
#[tokio::test]
async fn d11_no_copy_of_a_broadcast_gives_a_notice() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let copies = [(); 3].map(|()| here.message(&there));
    let [delivered, queued, refused] = &copies;
    let kept = here.store.queue_copies(MessageId::random(), &copies, HOUR);
    kept.await.unwrap();
    here.store
        .accepted(&there.key(), id(delivered))
        .await
        .unwrap();
    let named = here.queue(&there, HOUR).await;
    let named_and_refused = here.queue(&there, HOUR).await;
    let (key, reason) = (there.key(), Refusal::TooLarge);
    for refused in [refused, &named_and_refused] {
        let refused = here.store.refused(&key, id(refused), reason);
        refused.await.unwrap();
    }
    here.wait(HOUR);
    here.store.sweep().await.unwrap();
    let end = Receipt {
        id: id(delivered),
        end: End::Expired,
    };
    here.store.ended(&there.key(), end).await.unwrap();

    for (copy, end) in [
        (delivered, Sent::Expired),
        (queued, Sent::Expired),
        (refused, Sent::Refused),
    ] {
        assert_eq!(here.sent(copy).await, Some(end));
    }
    // Asked for the same broadcast again, `send` looks at each copy.
    for looked in [false, true] {
        let unread = here.store.unread(&api()).await.unwrap();
        assert_eq!(
            (unread.notices, unread.listed),
            if looked { (0, 2) } else { (2, 0) }
        );
        let refused = Notice {
            end: End::Refused,
            reason: Some(reason.into()),
            ..expired(&named_and_refused)
        };
        assert_eq!(here.notices().await, [refused, expired(&named)]);
        for copy in &copies {
            here.store.fate(&api(), id(copy)).await.unwrap();
        }
    }
    here = here.reopen().await;
    assert_eq!(here.notices().await.len(), 2);
}

#[tokio::test]
async fn d11_a_message_that_expires_before_it_is_sent_gives_one_notice() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let short = here.queue(&there, HOUR).await;
    let long = here.queue(&there, HOUR * 2).await;
    here.wait(HOUR - Duration::from_millis(1));
    here.store.sweep().await.unwrap();
    assert_eq!(here.notices().await, []);
    here.wait(Duration::from_millis(1));
    for _ in 0..2 {
        here.store.sweep().await.unwrap();
        assert_eq!(here.notices().await, [expired(&short)]);
    }
    assert_eq!(here.sent(&short).await, Some(Sent::Expired));
    assert_eq!(here.sent(&long).await, Some(Sent::Queued));
}

#[tokio::test]
async fn a_notice_says_that_the_mailbox_was_full() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let third = Machine::new(3).await;
    let full = Refusal::MailboxFull;
    let held = here.queue(&there, HOUR).await;
    let behind = here.queue(&there, HOUR).await;
    let later = here.queue(&there, HOUR * 2).await;
    let elsewhere = here.queue(&third, HOUR).await;
    let other_mailbox = here.queue_between((api(), api()), &there, HOUR).await;
    let other_sender = here.queue_between((web(), web()), &there, HOUR).await;
    let (key, first) = (there.key(), id(&held));
    here.store.refused(&key, first, full).await.unwrap();
    here.wait(HOUR);
    here.store.sweep().await.unwrap();
    let because = |message| Notice {
        reason: Some(full.into()),
        ..expired(message)
    };
    let notices = [
        because(&held),
        because(&behind),
        expired(&elsewhere),
        expired(&other_mailbox),
    ];
    assert_eq!(here.notices().await, notices);
    assert_eq!(here.notices_of(&web()).await, [expired(&other_sender)]);
    assert_eq!(here.sent(&later).await, Some(Sent::Queued));

    // Nobody tried since then, so it is not known.
    here.wait(HOUR);
    here.store.sweep().await.unwrap();
    assert_eq!(here.notices().await[4..], [expired(&later)]);
}

/// The mailbox was full before that one and after it.
#[tokio::test]
async fn a_message_that_arrived_and_expired_there_does_not_blame_a_full_mailbox() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.queue(&there, HOUR).await;
    let next = here.queue(&there, HOUR * 2).await;
    let (key, first) = (there.key(), id(&message));
    let full = Refusal::MailboxFull;
    here.store.refused(&key, first, full).await.unwrap();
    here.store.accepted(&key, first).await.unwrap();
    here.store.refused(&key, id(&next), full).await.unwrap();
    here.wait(HOUR);
    here.store.sweep().await.unwrap();
    let (id, end) = (first, End::Expired);
    here.store.ended(&key, Receipt { id, end }).await.unwrap();
    let notice = Notice {
        delivered: true,
        ..expired(&message)
    };
    assert_eq!(here.notices().await, [notice]);
}

/// The other machine has it, so only that one knows whether it was read in time.
#[tokio::test]
async fn a_delivered_message_waits_for_its_receipt_not_for_the_clock() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.queue(&there, HOUR).await;
    here.store
        .accepted(&there.key(), id(&message))
        .await
        .unwrap();
    here.wait(DAY * 365);
    here.store.sweep().await.unwrap();
    assert_eq!(here.sent(&message).await, Some(Sent::Delivered));
    assert_eq!(here.notices().await, []);
}

#[tokio::test]
async fn d12_a_receipt_is_offered_until_it_is_confirmed() {
    let (here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let (one, two) = (here.message(&there), here.message(&there));
    let mut receipts = Vec::new();
    for message in [&one, &two] {
        there.handed(message, HOUR).await;
        there.ack(&here, message).await;
        receipts.push(Receipt {
            id: id(message),
            end: End::Acked,
        });
    }
    let other = Machine::new(3).await;
    for _ in 0..2 {
        assert_eq!(there.receipts(&here).await, receipts);
        assert_eq!(there.receipts(&other).await, [], "not its messages");
        there.store.confirmed(&other.key(), id(&one)).await.unwrap();
        there = there.reopen().await;
    }
    let some = there.store.receipts(&here.key(), 1).await.unwrap();
    assert_eq!(some, receipts[..1], "no more than asked for");
    there.store.confirmed(&here.key(), id(&one)).await.unwrap();
    there = there.reopen().await;
    assert_eq!(there.receipts(&here).await, receipts[1..]);
}

/// Otherwise its receipt would never be sent.
#[tokio::test]
async fn d12_a_confirmation_that_comes_too_early_changes_nothing() {
    let (here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.message(&there);
    there.handed(&message, HOUR).await;
    there
        .store
        .confirmed(&here.key(), id(&message))
        .await
        .unwrap();
    there.ack(&here, &message).await;
    assert_eq!(there.receipts(&here).await.len(), 1);
}

/// The clocks of the two are 1000 days apart.
#[tokio::test]
async fn d13_time_left_travels_and_no_date() {
    let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.queue(&there, HOUR * 3).await;
    here.wait(HOUR);
    here = here.reopen().await;
    let offered = here.store.offered(&there.key(), 1).await.unwrap();
    assert_eq!(offered[0].expires_in, HOUR * 2);
    assert_eq!(offered[0].message, *message.message());

    there.handed(&message, offered[0].expires_in).await;
    there.wait(HOUR * 2 - Duration::from_millis(1));
    there = there.reopen().await;
    assert_eq!(there.waiting().await, 1);
    there.wait(Duration::from_millis(1));
    assert_eq!(there.waiting().await, 0);
    let receipt = Receipt {
        id: id(&message),
        end: End::Expired,
    };
    assert_eq!(there.receipts(&here).await, [receipt]);
}

#[tokio::test]
async fn what_has_no_time_left_is_not_offered() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    here.queue(&there, HOUR).await;
    let next = here.queue(&there, HOUR * 2).await;
    here.wait(HOUR);
    let offered = here.store.offered(&there.key(), 10).await.unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].message, *next.message());
}

#[tokio::test]
async fn nobody_makes_a_message_live_longer_than_the_longest_time() {
    let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.queue(&there, EXPIRY_MAX * 2).await;
    let offered = here.store.offered(&there.key(), 1).await.unwrap();
    assert_eq!(offered[0].expires_in, EXPIRY_MAX);
    there.handed(&message, Duration::MAX).await;
    there.wait(EXPIRY_MAX);
    assert_eq!(there.waiting().await, 0);
}

/// Without waiting for the next sweep.
#[tokio::test]
async fn an_expired_message_takes_no_room_wakes_nobody_and_cannot_be_acknowledged() {
    let (here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let old = [here.message(&there), here.message(&there)];
    for message in &old {
        there.handed(message, HOUR).await;
    }
    let new = here.message(&there);
    let full = Received::Refused(Refusal::MailboxFull);
    assert_eq!(there.handed(&new, HOUR).await, full);
    there.wait(HOUR);
    assert_eq!(there.ack(&here, &old[0]).await, Acked::Before);
    assert_eq!(there.handed(&new, HOUR).await, Received::Accepted);
    assert_eq!(there.store.announce(&web()).await.unwrap().len(), 1);
    assert_eq!(there.handed(&old[0], HOUR).await, Received::Accepted);
    assert_eq!(there.waiting().await, 1, "a repeat does not bring it back");
}

#[tokio::test]
async fn nobody_is_reminded_of_what_has_run_out() {
    let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.queue(&there, HOUR).await;
    there.handed(&message, HOUR).await;
    there.store.mailbox(&web(), Part::ALL).await.unwrap();
    let listed = async |machine: &Machine| machine.store.unread(&web()).await.unwrap().listed;
    assert_eq!(listed(&there).await, 1);
    there.wait(HOUR);
    assert_eq!(listed(&there).await, 0);
}

/// Otherwise its messages would live, and fill mailboxes, until that wrong date.
#[tokio::test]
async fn a_clock_that_was_ahead_leaves_no_far_deadlines() {
    let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let mut messages = Vec::new();
    for machine in [&here, &there] {
        machine.wait(DAY * 365);
    }
    for _ in 0..2 {
        let message = here.queue(&there, HOUR).await;
        there.handed(&message, HOUR).await;
        messages.push(message);
    }
    there.ack(&here, &messages[0]).await;
    there
        .store
        .confirmed(&here.key(), id(&messages[0]))
        .await
        .unwrap();
    let receipt = Receipt {
        id: id(&messages[0]),
        end: End::Acked,
    };
    here.store.ended(&there.key(), receipt).await.unwrap();

    for machine in [&mut here, &mut there] {
        *machine.time.lock().unwrap() -= DAY * 365;
        machine.store.sweep().await.unwrap();
        machine.wait(EXPIRY_MAX);
        machine.store.sweep().await.unwrap();
    }
    assert_eq!(here.sent(&messages[1]).await, Some(Sent::Expired));
    // The other one is there as long as its steps, which still have the wrong time. The next step takes them along.
    assert_eq!(here.sent(&messages[0]).await, Some(Sent::Acked));
    for machine in [&mut here, &mut there] {
        machine.wait(EXPIRY_MAX);
        machine.store.sweep().await.unwrap();
    }
    assert_eq!(here.sent(&messages[0]).await, None, "forgotten");
    let rows;
    (there, rows) = there.rows("inbox").await;
    assert_eq!(rows, (1, 0), "one forgotten, one expired");
    assert_eq!(there.receipts(&here).await.len(), 1);
}

#[tokio::test]
async fn the_text_is_deleted_when_the_message_ends() {
    let mut there = Machine::new(2).await;
    for end in ["acked", "expired"] {
        let mut here = Machine::new(1).await;
        let message = here.queue(&there, HOUR).await;
        there.handed(&message, HOUR).await;
        let rows;
        (there, rows) = there.rows("inbox").await;
        assert_eq!(rows.1, 1, "{end}");
        if end == "acked" {
            there.ack(&here, &message).await;
        } else {
            there.wait(HOUR);
            here.wait(HOUR);
            there.store.sweep().await.unwrap();
            here.store.sweep().await.unwrap();
            let rows;
            (_, rows) = here.rows("outbox").await;
            assert_eq!(rows, (1, 0), "{end}");
        }
        let rows;
        (there, rows) = there.rows("inbox").await;
        assert_eq!(rows.1, 0, "{end}");
    }
}

/// The receipt may never come, and the other machine has the text by then.
#[tokio::test]
async fn the_sender_keeps_no_text_that_was_delivered_or_refused() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let by = there.key();
    let rows;
    let delivered = here.queue(&there, HOUR).await;
    let refused = here.queue(&there, HOUR).await;
    let ended = here.queue(&there, HOUR).await;
    (here, rows) = here.rows("outbox").await;
    assert_eq!(rows, (3, 3));
    here.store.accepted(&by, id(&delivered)).await.unwrap();
    let refuse = here.store.refused(&by, id(&refused), Refusal::TooLarge);
    refuse.await.unwrap();
    let receipt = Receipt {
        id: id(&ended),
        end: End::Acked,
    };
    here.store.ended(&by, receipt).await.unwrap();
    let (_, rows) = here.rows("outbox").await;
    assert_eq!(rows, (3, 0));
}

#[tokio::test]
async fn what_ended_is_forgotten_after_30_days() {
    let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.queue(&there, HOUR).await;
    let receipt = Receipt {
        id: id(&message),
        end: End::Expired,
    };
    there.handed(&message, HOUR).await;
    there.wait(HOUR);
    there.store.sweep().await.unwrap();
    there
        .store
        .confirmed(&here.key(), receipt.id)
        .await
        .unwrap();
    here.store.ended(&there.key(), receipt).await.unwrap();
    for (wait, left) in [
        (DAY * 30 - Duration::from_millis(1), 1),
        (Duration::from_millis(1), 0),
    ] {
        for machine in [&mut here, &mut there] {
            machine.wait(wait);
            machine.store.sweep().await.unwrap();
        }
        let rows;
        (there, rows) = there.rows("inbox").await;
        assert_eq!(rows.0, left);
        assert_eq!(here.sent(&message).await.is_some(), left == 1);
        assert_eq!(here.notices().await.len() as i64, left);
    }
}

/// Its first message is still kept, and only one can have the id.
#[tokio::test]
async fn an_id_that_another_mailbox_used_is_named_as_the_reason() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let question = there.message(&here);
    here.handed(&question, HOUR).await;
    let first = here.queue(&there, HOUR).await;
    here.store.accepted(&there.key(), id(&first)).await.unwrap();
    let again = here.key.sign(Draft {
        id: id(&first),
        from: web(),
        in_reply_to: Some(id(&question)),
        ..here.draft(&there)
    });
    let queued = here.store.queue(from_ref(&again), HOUR).await;
    assert!(matches!(queued, Err(StoreError::IdUsed)), "{queued:?}");
    assert_eq!(here.waiting().await, 1, "the question is not answered");

    // The mailbox is forgotten, and its session comes back.
    here.store.leave(&api()).await.unwrap();
    here.wait(DAY * 31);
    here.store.sweep().await.unwrap();
    here.store.enter(Path::new("/api"), None).await.unwrap();
    let fate = here.store.fate(&api(), id(&first)).await.unwrap();
    assert_eq!(fate, None);
    let queued = here.store.queue(from_ref(&first), HOUR).await;
    assert!(matches!(queued, Err(StoreError::IdUsed)), "{queued:?}");
}

/// Its sender would never learn how it ended (D12), or it would come back as new (D2).
#[tokio::test]
async fn what_is_still_needed_is_never_forgotten() {
    let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let message = here.message(&there);
    there.handed(&message, HOUR).await;
    let sent = here.queue(&there, HOUR).await;
    here.store.accepted(&there.key(), id(&sent)).await.unwrap();
    for machine in [&mut here, &mut there] {
        machine.wait(DAY * 365);
        machine.store.sweep().await.unwrap();
        machine.wait(DAY * 365);
        machine.store.sweep().await.unwrap();
    }
    assert_eq!(there.receipts(&here).await.len(), 1);
    assert_eq!(here.sent(&sent).await, Some(Sent::Delivered));
}

/// Each one leaves the index in which the next one is found.
#[tokio::test]
async fn hundreds_of_messages_can_expire_at_once() {
    let (mut here, there) = (Machine::new(1).await, Machine::new(2).await);
    let limits = Limits {
        mailbox_messages: 1000,
        ..LIMITS
    };
    let mut later = Vec::new();
    for number in 0..400 {
        // Not in the order in which they expire.
        let time = HOUR * (1 + number * 7 % 4);
        let message = there.message(&here);
        let received = here.store.handed(&message, time, &limits).await;
        assert_eq!(received.unwrap(), Received::Accepted);
        if time > HOUR * 2 {
            later.push(id(&message));
        }
    }
    here.wait(HOUR * 2);
    let page = here.store.mailbox(&web(), Part::ALL).await.unwrap();
    let left: Vec<_> = page.messages.iter().map(|one| one.message.id).collect();
    assert_eq!(left, later);
    let receipts = here.store.receipts(&there.key(), 1000).await.unwrap();
    assert_eq!(receipts.len(), 200);
    here.wait(HOUR * 2);
    assert_eq!(here.waiting().await, 0);
    let receipts = here.store.receipts(&there.key(), 1000).await.unwrap();
    assert_eq!(receipts.len(), 400);
}

/// Whatever looks at a mailbox ends what waited too long there. The node then tells their senders at
/// once, so the store says that it happened, once.
#[tokio::test]
async fn a_look_that_ends_received_messages_by_their_time_says_so_once() {
    let (mut here, mut there) = (Machine::new(1).await, Machine::new(2).await);
    let part = Part {
        after: 0,
        at_most: 10,
        bytes: 10_000,
    };
    let looks: [&str; 5] = ["mailbox", "announce", "receive", "pass on", "in full"];
    for look in looks {
        let message = here.queue(&there, HOUR).await;
        assert!(matches!(
            there.handed(&message, HOUR).await,
            Received::Accepted
        ));
        there.store.ended_by_time();
        there.store.mailbox(&web(), part).await.unwrap();
        assert!(!there.store.ended_by_time(), "{look}: nothing ended yet");
        there.wait(HOUR);
        match look {
            "mailbox" => drop(there.store.mailbox(&web(), part).await.unwrap()),
            "announce" => drop(there.store.announce(&web()).await.unwrap()),
            "pass on" => drop(there.store.to_pass_on(&web(), id(&message)).await.unwrap()),
            "in full" => drop(there.store.with_id(&web(), id(&message)).await.unwrap()),
            _ => {
                let next = here.queue(&there, HOUR).await;
                there.handed(&next, HOUR).await;
            }
        }
        assert!(there.store.ended_by_time(), "{look}");
        assert!(!there.store.ended_by_time(), "{look}: once");
        // Whatever the last one left.
        there.wait(HOUR);
        there.store.sweep().await.unwrap();
    }
}
