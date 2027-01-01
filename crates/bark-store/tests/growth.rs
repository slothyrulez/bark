//! What must take the same time, however many ended messages are kept.

mod common;

use common::Handed;
use std::path::Path;
use std::slice::from_ref;
use std::time::{Duration, Instant};

use bark_proto::{
    Draft, EXPIRY_MAX, MachineKey, MessageId, Refusal, SessionName, SigningKey, Text, Verified,
};
use bark_store::{Acked, Limits, Part, Received, Store, StoreKey};

/// How many messages have ended, in the outbox and in the inbox.
const ENDED: u32 = 60_000;
const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 1000,
};

fn key(machine: u8) -> MachineKey {
    SigningKey::from_bytes(&[machine; 32]).machine_key()
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

/// Between `web` on machine 1, where the store is, and `db` on machine 2.
fn message(from: (u8, &str), to: (u8, &str)) -> Verified {
    SigningKey::from_bytes(&[from.0; 32]).sign(Draft {
        id: MessageId::random(),
        from: name(from.1),
        from_id: None,
        to: name(to.1),
        to_machine: key(to.0),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    })
}

/// All between the same two mailboxes as the messages below. Written as SQL: the store itself would
/// take minutes. Of those that were sent, a third was refused, a third expired, and a third was read. Half
/// of those that nobody read are copies of broadcasts, and of the others the sender knows.
fn fill() -> String {
    let other = key(2);
    let numbers = format!(
        "WITH RECURSIVE numbers (n) AS
            (SELECT 1 UNION ALL SELECT n + 1 FROM numbers WHERE n < {ENDED})"
    );
    format!(
        "INSERT INTO outbox (id, from_session, from_mailbox, to_machine, to_session, state,
            broadcast, notice, expires_at, ended_at, queued_at, bytes, turn)
        {numbers} SELECT CAST(n AS TEXT), 'web', 1, '{other}', 'db',
            CASE n % 3 WHEN 0 THEN 'refused' WHEN 1 THEN 'expired' ELSE 'acked' END,
            CASE WHEN n % 3 <> 2 AND n % 2 = 0 THEN 'all' END,
            CASE WHEN n % 3 <> 2 AND n % 2 = 1 THEN 2 ELSE 0 END,
            1, 1, 1, 5, n FROM numbers;
        INSERT INTO inbox (id, from_session, mailbox, from_machine, to_session, state, announced,
            seen, confirmed, expires_at, ended_at, arrived_at, bytes)
        {numbers} SELECT CAST(n AS TEXT), 'db', 1, '{other}', 'web', 'acked', 1, 1, 1, 1, 1, 1, 5
            FROM numbers;
        INSERT INTO history (position, at, kind, reason, id, way, machine, from_session,
            to_session, digest, hash)
        {numbers} SELECT n, 1, 'delivered', '', CAST(n AS TEXT), 'out', '{other}', 'web', 'db',
            zeroblob(32), zeroblob(32) FROM numbers;
        UPDATE history_ends SET last = {ENDED};
        -- As old as all that, so that it has heard of none of those steps.
        INSERT INTO mailboxes (name, folder, used_at, pairings_seen)
            VALUES ('web', CAST('/web' AS BLOB), 1, 0);"
    )
}

async fn open(path: &Path, fill: Option<&str>) -> Store {
    let store_key = StoreKey::from_bytes(&[7; 32]);
    let migrations = [Store::migrations(), fill.as_slice()].concat();
    let store = Store::open_with(path, &store_key, &migrations).await;
    let mut store = store.unwrap();
    let entered = store.enter(Path::new("/web"), None).await.unwrap();
    assert_eq!(entered, name("web"));
    store
}

type Steps = Vec<(&'static str, Duration)>;

/// How long each step takes in each store. The shortest of many times: what else runs on the machine
/// only makes one longer. The stores take turns, so that a machine that gets slower is so for both.
async fn times<const N: usize>(mut stores: [Store; N]) -> [Steps; N] {
    let mut shortest = [const { Steps::new() }; N];
    for _ in 0..30 {
        for (store, shortest) in stores.iter_mut().zip(&mut shortest) {
            let steps = steps(store).await;
            if shortest.is_empty() {
                *shortest = steps;
            } else {
                for (known, (_, time)) in shortest.iter_mut().zip(steps) {
                    known.1 = known.1.min(time);
                }
            }
        }
    }
    shortest
}

async fn steps(store: &mut Store) -> Steps {
    let (web, other) = (name("web"), key(2));
    let (out, back) = (
        message((1, "web"), (2, "db")),
        message((2, "db"), (1, "web")),
    );
    let (sent, came) = (out.message().id, back.message().id);
    let mut steps = Vec::new();
    let mut last = Instant::now();
    let mut took = |what| {
        steps.push((what, last.elapsed()));
        last = Instant::now();
    };
    store.queue(from_ref(&out), EXPIRY_MAX).await.unwrap();
    took("queue");
    assert_eq!(store.offered(&other, 9).await.unwrap().len(), 1);
    took("offered");
    let full = Refusal::MailboxFull;
    store.refused(&other, sent, full).await.unwrap();
    took("hold back");
    store.fate(&web, sent).await.unwrap().unwrap();
    took("fate");
    let wrong = Refusal::BadSignature;
    store.refused(&other, sent, wrong).await.unwrap();
    took("refused");
    assert_eq!(store.unread(&web).await.unwrap().notices, 1);
    took("unread");
    assert_eq!(store.pairings(&web).await.unwrap(), []);
    took("pairings");
    assert_eq!(store.notices(&web, 9).await.unwrap().notices.len(), 1);
    took("notices");
    assert_eq!(store.told(&web, sent).await.unwrap(), Acked::Now);
    took("told");

    let received = store.handed(&back, EXPIRY_MAX, &LIMITS).await.unwrap();
    assert_eq!(received, Received::Accepted);
    took("receive");
    assert_eq!(store.announce(&web).await.unwrap().len(), 1);
    took("announce");
    store.unheard(&web).await.unwrap();
    took("unheard");
    let page = store.mailbox(&web, Part::ALL).await.unwrap();
    assert_eq!(page.messages.len(), 1);
    took("mailbox");
    let acked = store.ack(&web, &other, came).await.unwrap();
    assert_eq!(acked, Acked::Now);
    took("ack");
    assert_eq!(store.receipts(&other, 9).await.unwrap().len(), 1);
    took("receipts");
    store.confirmed(&other, came).await.unwrap();
    took("confirmed");
    steps
}

#[tokio::test]
async fn a_full_store_is_as_fast_as_an_empty_one() {
    let folder = tempfile::tempdir().unwrap();
    let empty = open(&folder.path().join("empty.db"), None).await;
    let full = open(&folder.path().join("full.db"), Some(&fill())).await;
    let [empty, full] = times([empty, full]).await;
    let mut slow = Vec::new();
    for ((what, empty), (_, full)) in empty.into_iter().zip(full) {
        eprintln!("{what:10} {empty:>10.1?} {full:>10.1?}");
        if full > empty * 2 {
            slow.push(what);
        }
    }
    assert!(slow.is_empty(), "slower if full: {slow:?}");
}
