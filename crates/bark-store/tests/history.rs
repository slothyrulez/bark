//! The history that only grows: each step of a message once, and a chain that shows every change.

mod common;

use common::Handed;
use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use bark_proto::{
    Draft, EXPIRY_MAX, End, MachineKey, MessageId, Refusal, SessionName, SigningKey, Text, Verified,
};
use bark_store::{
    Acked, Break, Checked, Comer, Entry, Limits, Part, Receipt, Received, Renamed, Store, StoreKey,
    Why,
};
use proptest::prelude::*;
use proptest::test_runner::FileFailurePersistence;
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 1000,
};
const SOON: Duration = Duration::from_millis(1000);
const DAY: u64 = 24 * 60 * 60 * 1000;
/// Any day on which every bark had a history: a message from before may have no steps in it.
const START: u64 = 25_000 * DAY;

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn key(machine: u8) -> MachineKey {
    SigningKey::from_bytes(&[machine; 32]).machine_key()
}

fn message_with(id: MessageId, from: (u8, &str), to: (u8, &str)) -> Verified {
    SigningKey::from_bytes(&[from.0; 32]).sign(Draft {
        id,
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
        text: Text::from("SECRET"),
    })
}

fn message(from: (u8, &str), to: (u8, &str)) -> Verified {
    message_with(MessageId::random(), from, to)
}

/// Machine 1 with the mailboxes `web` and `api`, and a clock that stands still, in milliseconds.
struct Here {
    store: Store,
    clock: Arc<AtomicU64>,
    path: PathBuf,
    _folder: TempDir,
}

async fn open(path: &Path, clock: &Arc<AtomicU64>, migrations: &[&str]) -> Store {
    let reads = Arc::clone(clock);
    let store = Store::open_with(path, &StoreKey::from_bytes(&[7; 32]), migrations).await;
    store.unwrap().with_clock(move || {
        SystemTime::UNIX_EPOCH + Duration::from_millis(reads.load(Ordering::Relaxed))
    })
}

impl Here {
    async fn new() -> Self {
        Self::with(Store::migrations()).await
    }

    async fn with(migrations: &[&str]) -> Self {
        let mut here = Self::empty(migrations).await;
        here.enter().await;
        here
    }

    async fn empty(migrations: &[&str]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let clock = Arc::new(AtomicU64::new(10));
        let store = open(&path, &clock, migrations).await;
        Self {
            store,
            clock,
            path,
            _folder: folder,
        }
    }

    async fn enter(&mut self) {
        for folder in ["/web", "/api"] {
            self.store.enter(Path::new(folder), None).await.unwrap();
        }
    }

    /// Somebody who has the key changes the database.
    async fn edited(self, sql: &str) -> Self {
        let Self {
            store,
            clock,
            path,
            _folder,
        } = self;
        drop(store);
        let mut migrations = Store::migrations().to_vec();
        migrations.push(sql);
        Self {
            store: open(&path, &clock, &migrations).await,
            clock,
            path,
            _folder,
        }
    }

    fn at(&mut self, time: u64) -> &mut Store {
        self.clock.store(time, Ordering::Relaxed);
        &mut self.store
    }

    async fn queue(&mut self, at: u64, message: &Verified, expires_in: Duration) -> MessageId {
        let queued = self.at(at).queue(from_ref(message), expires_in).await;
        queued.unwrap();
        message.message().id
    }

    async fn handed(&mut self, at: u64, message: &Verified, expires_in: Duration) -> MessageId {
        let received = self.at(at).handed(message, expires_in, &LIMITS).await;
        assert_eq!(received.unwrap(), Received::Accepted);
        message.message().id
    }

    async fn list(&mut self, at: u64, of: &str) {
        self.at(at).mailbox(&name(of), Part::ALL).await.unwrap();
    }

    /// Some that wait for another machine, one after the other.
    async fn fill(&mut self, times: impl IntoIterator<Item = u64>) {
        for time in times {
            self.queue(time, &message((1, "web"), (2, "db")), EXPIRY_MAX)
                .await;
        }
    }

    async fn entries(&self) -> Vec<Entry> {
        self.store.history().await.unwrap()
    }

    /// When, what and why.
    async fn steps(&self) -> Vec<(i64, String, String)> {
        let steps = self.entries().await.into_iter();
        steps.map(|it| (it.at, it.kind, it.reason)).collect()
    }

    async fn kinds(&self) -> Vec<String> {
        let entries = self.entries().await.into_iter();
        entries.map(|it| it.kind).collect()
    }

    async fn times(&self) -> Vec<i64> {
        self.entries().await.into_iter().map(|it| it.at).collect()
    }

    async fn check(&self) -> Checked {
        self.store.check(&key(1)).await.unwrap()
    }

    async fn is_whole(&self) {
        let checked = self.check().await;
        assert_eq!(checked.broken, None);
        let entries = self.entries().await;
        let since = entries.first().map(|first| first.at);
        assert_eq!((checked.steps, checked.since), (entries.len(), since));
        let size = self.store.history_size().await.unwrap();
        assert_eq!(size, (entries.len(), since));
    }

    async fn breaks_at(&self, position: i64, why: Why) {
        let broken = self.check().await.broken.unwrap();
        assert_eq!((broken.position, broken.why), (position, why));
        assert_eq!(broken.message, None);
    }

    /// Not the chain: what `bark log` shows of this message is not what the history says.
    async fn differs(&self, message: MessageId, why: Why, case: &str) {
        let broken = self.check().await.broken;
        let broken = broken.map(|it| (it.message, it.why));
        assert_eq!(broken, Some((Some(message), why)), "{case}");
    }
}

fn receipt(id: MessageId, end: End) -> Receipt {
    Receipt { id, end }
}

fn step(at: i64, kind: &str) -> (i64, String, String) {
    (at, kind.into(), String::new())
}

#[tokio::test]
async fn each_step_of_a_message_between_two_sessions_here_is_there_once() {
    let mut here = Here::new().await;
    here.is_whole().await;
    let message = message((1, "web"), (1, "api"));
    let id = here.queue(100, &message, EXPIRY_MAX).await;
    let full = Refusal::MailboxFull;
    for at in [200, 300] {
        here.at(at).refused(&key(1), id, full).await.unwrap();
    }
    for at in [400, 405] {
        here.handed(at, &message, EXPIRY_MAX).await;
    }
    for at in [410, 420] {
        here.at(at).accepted(&key(1), id).await.unwrap();
    }
    // Too late: it was taken.
    here.at(430).refused(&key(1), id, full).await.unwrap();
    let large = Refusal::TooLarge;
    here.at(440).refused(&key(1), id, large).await.unwrap();
    for at in [500, 550] {
        here.list(at, "api").await;
    }
    for at in [600, 650] {
        here.at(at).ack(&name("api"), &key(1), id).await.unwrap();
    }
    let end = End::Acked;
    for at in [700, 750] {
        let receipt = Receipt { id, end };
        here.at(at).ended(&key(1), receipt).await.unwrap();
        here.at(at).confirmed(&key(1), id).await.unwrap();
    }
    let held = (200, "held_back".into(), "mailbox_full".into());
    let expected = [
        step(100, "queued"),
        held,
        step(410, "delivered"),
        step(500, "listed"),
        step(600, "acked"),
    ];
    assert_eq!(here.steps().await, expected);
    let entries = here.entries().await;
    for (entry, position) in entries.iter().zip(1..) {
        assert_eq!(entry.position, position);
        assert_eq!(entry.id, id.to_string());
        assert_eq!(entry.machine, key(1).to_string());
        let names = (entry.from.as_str(), entry.to.as_str());
        assert_eq!(names, ("web", "api"));
        let way = match entry.position {
            1..=3 => "sent",
            _ => "received",
        };
        assert_eq!(entry.way, way, "{position}");
    }
    here.is_whole().await;
}

#[tokio::test]
async fn each_step_of_a_message_between_two_machines_is_there_once() {
    let mut here = Here::new().await;
    let to_them = || message((1, "web"), (2, "db"));
    let read = here.queue(100, &to_them(), EXPIRY_MAX).await;
    for at in [200, 210] {
        here.at(at).accepted(&key(2), read).await.unwrap();
    }
    let end = End::Acked;
    for at in [300, 310] {
        let receipt = Receipt { id: read, end };
        here.at(at).ended(&key(2), receipt).await.unwrap();
    }
    let unknown = Refusal::UnknownRecipient;
    let refused = here.queue(400, &to_them(), EXPIRY_MAX).await;
    for at in [500, 510] {
        // Only the machine it is for can refuse it.
        here.at(at)
            .refused(&key(3), refused, unknown)
            .await
            .unwrap();
        here.at(at)
            .refused(&key(2), refused, unknown)
            .await
            .unwrap();
    }
    let theirs = here
        .handed(600, &message((2, "db"), (1, "api")), EXPIRY_MAX)
        .await;
    here.list(700, "api").await;
    here.at(800)
        .ack(&name("api"), &key(2), theirs)
        .await
        .unwrap();
    let why = (500, "refused".into(), "unknown_recipient".into());
    let expected = [
        step(100, "queued"),
        step(200, "delivered"),
        step(300, "acked"),
        step(400, "queued"),
        why,
        step(600, "arrived"),
        step(700, "listed"),
        step(800, "acked"),
    ];
    assert_eq!(here.steps().await, expected);
    let last = here.entries().await.pop().unwrap();
    assert_eq!(last.way, "received");
    assert_eq!(last.machine, key(2).to_string());
    here.is_whole().await;
}

#[tokio::test]
async fn a_reply_writes_the_end_of_what_it_answers() {
    let mut here = Here::new().await;
    let theirs = here
        .handed(100, &message((2, "db"), (1, "api")), EXPIRY_MAX)
        .await;
    // A session answers only what it has listed.
    here.at(150).mailbox(&name("api"), Part::ALL).await.unwrap();
    let reply = SigningKey::from_bytes(&[1; 32]).sign(Draft {
        id: MessageId::random(),
        from: name("api"),
        from_id: None,
        to: name("db"),
        to_machine: key(2),
        in_reply_to: Some(theirs),
        depth: 1,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("SECRET"),
    });
    let answered = here.at(200).queue(from_ref(&reply), EXPIRY_MAX).await;
    assert_eq!(answered.unwrap(), Some(Acked::Now));
    let expected = [
        step(100, "arrived"),
        step(150, "listed"),
        step(200, "acked"),
        step(200, "queued"),
    ];
    assert_eq!(here.steps().await, expected);
}

#[tokio::test]
async fn what_runs_out_together_gets_one_row_each_in_order() {
    let mut here = Here::new().await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(here.queue(100, &message((1, "web"), (2, "db")), SOON).await);
        ids.push(
            here.handed(100, &message((2, "db"), (1, "api")), SOON)
                .await,
        );
    }
    here.list(200, "api").await;
    for at in [5000, 6000] {
        here.at(at).sweep().await.unwrap();
    }
    let entries = here.entries().await;
    let of = |kind: &str| {
        let of_kind = entries.iter().filter(|entry| entry.kind == kind);
        of_kind.map(|it| it.id.clone()).collect::<Vec<_>>()
    };
    let every_second = |first: usize| {
        let ids = ids.iter().skip(first).step_by(2);
        ids.map(ToString::to_string).collect::<Vec<_>>()
    };
    assert_eq!(of("listed"), every_second(1));
    assert_eq!(of("expired"), [every_second(0), every_second(1)].concat());
    here.is_whole().await;
}

#[tokio::test]
async fn a_mailbox_that_is_given_up_ends_its_messages_in_the_history_too() {
    let mut here = Here::new().await;
    here.store.leave(&name("api")).await.unwrap();
    here.handed(29 * DAY, &message((2, "db"), (1, "api")), EXPIRY_MAX)
        .await;
    here.at(31 * DAY).sweep().await.unwrap();
    assert_eq!(here.kinds().await, ["arrived", "expired"]);
    here.is_whole().await;
}

/// The node stopped before its own outbox knew that the message is in the mailbox.
#[tokio::test]
async fn a_message_between_two_sessions_here_ends_once() {
    let mut here = Here::new().await;
    let sent = message((1, "web"), (1, "api"));
    here.queue(100, &sent, SOON).await;
    here.handed(200, &sent, SOON).await;
    here.at(5000).sweep().await.unwrap();
    let expected = [step(100, "queued"), step(5000, "expired")];
    assert_eq!(here.steps().await, expected);
    assert_eq!(here.entries().await[1].way, "received");

    // One that never came that far ends in the outbox.
    here.queue(6000, &sent_again(), SOON).await;
    here.at(9000).sweep().await.unwrap();
    assert_eq!(here.kinds().await[2..], ["queued", "expired"]);
    assert_eq!(here.entries().await[3].way, "sent");
    here.is_whole().await;
}

fn sent_again() -> Verified {
    message((1, "web"), (1, "api"))
}

/// Ids are unique only per machine, and a machine can choose them.
#[tokio::test]
async fn another_machine_cannot_hide_a_step_with_a_message_of_the_same_id() {
    let mut here = Here::new().await;
    let id = here
        .queue(100, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    here.handed(200, &message_with(id, (2, "db"), (1, "api")), EXPIRY_MAX)
        .await;
    let end = End::Acked;
    let receipt = Receipt { id, end };
    here.at(300).ended(&key(2), receipt).await.unwrap();
    assert_eq!(here.kinds().await, ["queued", "arrived", "acked"]);
    here.is_whole().await;
}

#[tokio::test]
async fn a_new_name_of_a_mailbox_is_a_step() {
    let mut here = Here::new().await;
    let (web, api, site) = (name("web"), name("api"), name("site"));
    let store = here.at(100);
    // None of these changes a name.
    assert_eq!(store.rename(&web, &web).await.unwrap(), Renamed::Done);
    assert_eq!(store.rename(&web, &api).await.unwrap(), Renamed::Taken);
    assert_eq!(store.rename(&site, &api).await.unwrap(), Renamed::Unknown);
    assert_eq!(store.rename(&web, &site).await.unwrap(), Renamed::Done);
    let entries = here.entries().await;
    assert_eq!(entries.len(), 1);
    let entry = &entries[0];
    assert_eq!((entry.at, entry.kind.as_str()), (100, "renamed"));
    let names = (entry.from.as_str(), entry.to.as_str());
    assert_eq!(names, ("web", "site"));
    let rest = [&entry.reason, &entry.id, &entry.way, &entry.machine];
    assert_eq!(rest, [""; 4]);
    here.is_whole().await;
}

/// That a mailbox closes and opens is none. If it gets another name with that, that is one.
#[tokio::test]
async fn a_closed_mailbox_that_opens_under_another_name_is_a_step() {
    let mut here = Here::new().await;
    let (web, folder) = (name("web"), Path::new("/web"));
    for (time, new_one, expected) in [(100, false, "web"), (200, true, "web-2")] {
        let store = here.at(time);
        store.leave(&web).await.unwrap();
        assert_eq!(store.close_empty(from_ref(&web)).await.unwrap(), 1);
        if new_one {
            let comer = Comer {
                conversation: Some("another"),
                ..Comer::default()
            };
            assert_eq!(store.enter_as(folder, &comer).await.unwrap(), web);
        }
        let opened = store.enter(folder, None).await.unwrap();
        assert_eq!(opened, name(expected));
    }
    let entries = here.entries().await;
    let entries: Vec<_> = entries
        .iter()
        .map(|it| (it.at, it.kind.as_str(), it.from.as_str(), it.to.as_str()))
        .collect();
    assert_eq!(entries, [(200, "renamed", "web", "web-2")]);
    here.is_whole().await;
}

/// With another form, no row that was written before would fit any more.
#[tokio::test]
async fn a_digest_and_a_hash_have_one_fixed_form() {
    let mut here = Here::new().await;
    let id = "67e55044-10b1-426f-9247-bb680e5fe0c8".parse().unwrap();
    let sent = message_with(id, (1, "web"), (2, "db"));
    here.queue(1_700_000_000_000, &sent, EXPIRY_MAX).await;
    let full = Refusal::MailboxFull;
    here.at(1_700_000_000_001)
        .refused(&key(2), id, full)
        .await
        .unwrap();
    let (web, site) = (name("web"), name("site"));
    here.at(1_700_000_000_002)
        .rename(&web, &site)
        .await
        .unwrap();

    let machine = key(2).to_string();
    let id = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let expected = [
        ["queued", "", id, "sent", &machine, "web", "db"],
        [
            "held_back",
            "mailbox_full",
            id,
            "sent",
            &machine,
            "web",
            "db",
        ],
        ["renamed", "", "", "", "", "web", "site"],
    ];
    let mut before = [0; 32];
    let entries = here.entries().await;
    assert_eq!(entries.len(), 3);
    for ((entry, texts), number) in entries.iter().zip(expected).zip(1_i64..) {
        let numbers = [number, 1_699_999_999_999 + number].map(i64::to_be_bytes);
        let fields = numbers.iter().map(<[u8; 8]>::as_slice);
        let mut bytes = b"bark history 1\0".to_vec();
        for field in fields.chain(texts.map(str::as_bytes)) {
            bytes.extend((field.len() as u64).to_be_bytes());
            bytes.extend(field);
        }
        let digest = *blake3::hash(&bytes).as_bytes();
        assert_eq!(entry.digest, digest, "{number}");
        before = *blake3::hash(&[before, digest].concat()).as_bytes();
        assert_eq!(entry.hash, before, "{number}");
    }
    let shown = blake3::Hash::from_bytes(entries[1].digest).to_hex();
    assert_eq!(
        shown.as_str(),
        "1b5065fc8d060cb9ffda46a6e59c34b29394d8265e3acf648c762bea2d980ce0"
    );
    let shown = blake3::Hash::from_bytes(entries[2].hash).to_hex();
    assert_eq!(
        shown.as_str(),
        "17e0f2f1aeda0c55e0501b7577c875d81a067fc6090020de1a828d0d48c7b48c"
    );
}

#[tokio::test]
async fn a_changed_row_breaks_the_chain_whatever_was_changed() {
    for change in [
        "at = at + 1",
        "at = 'soon'",
        "kind = 'acked'",
        "reason = 'too_large'",
        "way = 'received'",
        "way = ''",
        "id = '67e55044-10b1-426f-9247-bb680e5fe0c8'",
        "machine = ''",
        "from_session = 'api'",
        "to_session = 'web'",
        // The same letters, but on the other side of the border.
        "from_session = 'we', to_session = 'bdb'",
        "digest = hash",
        "digest = 1",
        "hash = digest",
        "hash = x'00'",
    ] {
        let mut here = Here::new().await;
        here.fill(100..105).await;
        here.is_whole().await;
        let sql = format!("UPDATE history SET {change} WHERE position = 3");
        let here = here.edited(&sql).await;
        let checked = here.check().await;
        let broken = Break {
            position: 3,
            why: Why::Changed,
            message: None,
        };
        assert_eq!(checked.broken, Some(broken), "{change}");
    }
}

#[tokio::test]
async fn a_removed_row_breaks_the_chain() {
    // The first, one in the middle and the last.
    for position in [1, 3, 5] {
        let mut here = Here::new().await;
        here.fill(100..105).await;
        let sql = format!("DELETE FROM history WHERE position = {position}");
        let here = here.edited(&sql).await;
        here.breaks_at(position, Why::Missing).await;
    }
    let mut here = Here::new().await;
    here.fill(100..105).await;
    let here = here.edited("DELETE FROM history").await;
    here.breaks_at(1, Why::Missing).await;
    // And the numbers put right afterwards.
    let mut here = Here::new().await;
    here.fill(100..105).await;
    let here = here
        .edited(
            "DELETE FROM history WHERE position = 3;
            UPDATE history SET position = 3 WHERE position = 4;
            UPDATE history SET position = 4 WHERE position = 5",
        )
        .await;
    here.breaks_at(3, Why::Changed).await;
    let broken = here.check().await.broken.unwrap();
    let said = "step 3 was changed, or does not follow from the one before";
    assert_eq!(broken.to_string(), said);
}

/// All columns of a row, but for its position.
const COPY: &str =
    "at, kind, reason, id, way, machine, from_session, to_session, digest, hash FROM history";

#[tokio::test]
async fn a_row_put_in_breaks_the_chain() {
    let mut here = Here::new().await;
    here.fill(100..105).await;
    let between = format!(
        "UPDATE history SET position = 6 WHERE position = 5;
        UPDATE history SET position = 5 WHERE position = 4;
        UPDATE history SET position = 4 WHERE position = 3;
        INSERT INTO history SELECT 3, {COPY} WHERE position = 2"
    );
    let here = here.edited(&between).await;
    here.breaks_at(3, Why::Changed).await;

    let mut here = Here::new().await;
    here.fill(100..105).await;
    let before = format!("INSERT INTO history SELECT 0, {COPY} WHERE position = 1");
    let here = here.edited(&before).await;
    here.breaks_at(0, Why::Extra).await;
}

/// It fits the chain, but the node did not write it.
#[tokio::test]
async fn a_row_after_the_last_one_breaks_the_chain() {
    let mut here = Here::new().await;
    here.fill(100..105).await;
    let ends = "UPDATE history_ends SET last = 4,
        last_hash = (SELECT hash FROM history WHERE position = 4)";
    let here = here.edited(ends).await;
    here.breaks_at(5, Why::Extra).await;
    let broken = here.check().await.broken.unwrap();
    assert_eq!(broken.to_string(), "step 5 is not from bark");
}

#[tokio::test]
async fn a_last_row_that_is_not_the_one_the_node_wrote_breaks_the_chain() {
    let mut here = Here::new().await;
    here.fill(100..105).await;
    let here = here
        .edited("UPDATE history_ends SET last_hash = cut_hash")
        .await;
    here.breaks_at(5, Why::Last).await;
    let broken = here.check().await.broken.unwrap();
    assert_eq!(
        broken.to_string(),
        "step 5 is not the one that bark wrote last"
    );
}

/// Messages come first.
#[tokio::test]
async fn a_broken_history_goes_on_and_stays_broken() {
    let after = format!("INSERT INTO history SELECT 9, {COPY} WHERE position = 5");
    for (sql, position, why) in [
        (
            "UPDATE history SET at = 1 WHERE position = 2",
            2,
            Why::Changed,
        ),
        ("DELETE FROM history WHERE position = 5", 5, Why::Missing),
        ("DELETE FROM history", 1, Why::Missing),
        (
            "UPDATE history_ends SET last_hash = cut_hash",
            6,
            Why::Changed,
        ),
        // With a hash of no row.
        (
            "UPDATE history_ends SET last = 2, last_hash = x'07'",
            6,
            Why::Changed,
        ),
        (after.as_str(), 6, Why::Missing),
        ("DELETE FROM history_ends", 6, Why::Changed),
    ] {
        let mut here = Here::new().await;
        here.fill(100..105).await;
        let mut here = here.edited(sql).await;
        assert_ne!(here.check().await.broken, None, "{sql}");
        here.fill(200..203).await;
        let broken = Break {
            position,
            why,
            message: None,
        };
        assert_eq!(here.check().await.broken, Some(broken), "{sql}");
    }
}

/// What is said about both ends may be anything. Messages go on, and all is well again once the rows
/// from that time are dropped.
#[tokio::test]
async fn a_history_that_was_broken_is_whole_again_after_30_days() {
    for sql in [
        "UPDATE history SET kind = 'acked' WHERE position = 2",
        "DELETE FROM history WHERE position = 2",
        "DELETE FROM history",
        "DELETE FROM history_ends",
        "UPDATE history_ends SET last = 9223372036854775807",
        "UPDATE history_ends SET last = 9223372036854775806",
        "UPDATE history_ends SET last = -5",
        "UPDATE history_ends SET last = 'many'",
        "UPDATE history_ends SET cut = 9223372036854775807",
        "UPDATE history_ends SET cut_at = 9223372036854775807",
        "UPDATE history_ends SET last_hash = 1, cut_hash = 'none'",
        "UPDATE history_ends SET gap = last + 9",
        "UPDATE history SET position = 9223372036854775807 WHERE position = 5",
    ] {
        let mut here = Here::new().await;
        here.fill((0..5).map(|hour| START + hour)).await;
        let mut here = here.edited(sql).await;
        here.fill([START + DAY, START + 2 * DAY]).await;
        for day in [40, 50, 80, 120] {
            here.at(START + day * DAY).sweep().await.unwrap();
            here.fill([START + day * DAY]).await;
        }
        let checked = here.check().await;
        assert_eq!(checked.broken, None, "{sql}");
        assert!(checked.steps > 0, "{sql}");
    }
}

/// For somebody who asks again and again whether anything happened: one number that is cheap to read. It
/// stays when old rows are dropped and when the database is opened again.
#[tokio::test]
async fn the_number_of_the_last_step_goes_up_with_each_step_and_never_down() {
    let mut here = Here::new().await;
    assert_eq!(here.store.last_step().await.unwrap(), 0);
    here.fill([START, START + 1]).await;
    assert_eq!(here.store.last_step().await.unwrap(), 2);
    here.fill([START + DAY]).await;
    assert_eq!(here.store.last_step().await.unwrap(), 3);
    // Each of the three runs out, which is a step, and then nothing is left of the history.
    here.at(START + 90 * DAY).sweep().await.unwrap();
    here.at(START + 180 * DAY).sweep().await.unwrap();
    assert_eq!(here.entries().await, []);
    assert_eq!(here.store.last_step().await.unwrap(), 6);
    let mut here = here.edited("UPDATE history_ends SET one = 1").await;
    assert_eq!(here.store.last_step().await.unwrap(), 6);
    here.fill([START + 181 * DAY]).await;
    assert_eq!(here.store.last_step().await.unwrap(), 7);
}

#[tokio::test]
async fn rows_are_dropped_after_30_days_and_the_rest_still_checks() {
    let mut here = Here::new().await;
    assert_eq!(here.check().await.since, None);
    here.fill((0..5).map(|day| START + day * DAY)).await;
    // The first one is not old yet, and then it is.
    here.at(START + 30 * DAY - 1).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 1);
    here.at(START + 30 * DAY).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 2);
    here.is_whole().await;

    here.at(START + 32 * DAY).sweep().await.unwrap();
    let entries = here.entries().await;
    assert_eq!(entries[0].position, 4);
    here.is_whole().await;
    let since = Some((START + 3 * DAY) as i64);
    assert_eq!(here.check().await.since, since);

    // Nothing is left of it but where to go on.
    here.at(START + 90 * DAY).sweep().await.unwrap();
    here.at(START + 180 * DAY).sweep().await.unwrap();
    assert_eq!(here.entries().await, []);
    here.is_whole().await;
    here.fill([START + 181 * DAY]).await;
    assert!(here.entries().await[0].position > entries[1].position);
    here.is_whole().await;
    let here = here.edited("DELETE FROM history").await;
    assert_eq!(here.check().await.broken.unwrap().why, Why::Missing);
}

/// A row that was cut is not looked for. One that comes back is.
#[tokio::test]
async fn a_row_from_before_the_cut_breaks_the_chain() {
    let mut here = Here::new().await;
    here.fill([START, START + 5 * DAY]).await;
    here.at(START + 31 * DAY).sweep().await.unwrap();
    let back = format!("INSERT INTO history SELECT 1, {COPY} WHERE position = 2");
    let here = here.edited(&back).await;
    here.breaks_at(1, Why::Extra).await;
}

#[tokio::test]
async fn a_clock_that_was_a_year_ahead_neither_blocks_the_cut_nor_drops_too_early() {
    let mut here = Here::new().await;
    let day = |day: u64| START + day * DAY;
    here.fill([day(0), day(1)]).await;
    here.fill([day(367), day(368)]).await;
    here.fill([day(4), day(5)]).await;
    let ahead = [day(367), day(368)].map(|time| time as i64);

    // Correcting the other tables leaves the history alone.
    here.at(day(5)).sweep().await.unwrap();
    assert_eq!(here.times().await[2..4], ahead);
    here.is_whole().await;
    // They stay as long as the ones after them.
    here.at(day(33)).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 3);
    here.is_whole().await;
    here.at(day(34)).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 6);
    here.is_whole().await;
}

/// It dropped rows while it was ahead, and noted the time of the last one.
#[tokio::test]
async fn a_cut_by_a_clock_that_was_ahead_does_not_block_the_next_one() {
    let mut here = Here::new().await;
    let day = |day: u64| START + day * DAY;
    here.fill([day(400)]).await;
    here.at(day(430)).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 2);
    // It was set right.
    here.fill([day(1)]).await;
    let first = here.entries().await.len() as i64;
    here.at(day(31)).sweep().await.unwrap();
    assert!(here.entries().await[0].position > first);
    here.is_whole().await;
}

#[tokio::test]
async fn rows_of_the_same_moment_are_dropped_together() {
    let mut here = Here::new().await;
    here.fill([START; 3]).await;
    here.at(START + 30 * DAY).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 4);
    here.is_whole().await;
    // One from right now is not old, whatever comes after it.
    let mut here = Here::new().await;
    here.fill([START + 30 * DAY, START]).await;
    here.at(START + 30 * DAY).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 1);
}

#[tokio::test]
async fn a_clock_that_jumped_back_neither_blocks_the_cut_nor_drops_too_early() {
    let mut here = Here::new().await;
    let day = |day: u64| START + day * DAY;
    here.fill([day(0)]).await;
    // It started in 1970, on the 20th day, and was set right on the 21st.
    here.fill([5, 6]).await;
    here.fill([day(21), day(22)]).await;
    here.at(day(22)).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 1);
    // Nobody knows how old those two are. They go with the next one.
    here.at(day(30)).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 2);
    here.at(day(50)).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 2);
    here.is_whole().await;
    here.at(day(51)).sweep().await.unwrap();
    assert_eq!(here.entries().await[0].position, 5);
    here.is_whole().await;
}

#[tokio::test]
async fn messages_from_before_the_history_get_rows_from_now_on() {
    let all = Store::migrations();
    let before = all.iter().position(|sql| sql.contains("history")).unwrap();
    // As the bark of that time wrote it, which knew no history.
    let sql = format!(
        "{}; INSERT INTO outbox (id, from_session, to_machine, to_session, state, message,
            expires_at, queued_at, bytes, turn)
        VALUES ('67e55044-10b1-426f-9247-bb680e5fe0c8', 'web', '{}', 'db', 'queued', '{{}}',
            {}, 50, 5, 1)",
        all[before - 1],
        key(2),
        i64::MAX
    );
    let old = [&all[..before - 1], &[sql.as_str()]].concat();
    let mut here = Here::empty(&old).await;
    here.store = open(&here.path, &here.clock, all).await;
    here.enter().await;

    assert_eq!(here.entries().await, []);
    here.is_whole().await;
    let id = "67e55044-10b1-426f-9247-bb680e5fe0c8".parse().unwrap();
    here.at(100).accepted(&key(2), id).await.unwrap();
    assert_eq!(here.steps().await, [step(100, "delivered")]);
    here.is_whole().await;
}

#[tokio::test]
async fn the_history_never_holds_a_text() {
    let mut here = Here::new().await;
    let sent = message((1, "web"), (1, "api"));
    let id = here.queue(100, &sent, EXPIRY_MAX).await;
    let full = Refusal::MailboxFull;
    here.at(110).refused(&key(1), id, full).await.unwrap();
    here.handed(200, &sent, EXPIRY_MAX).await;
    here.at(210).accepted(&key(1), id).await.unwrap();
    here.list(300, "api").await;
    here.at(400).ack(&name("api"), &key(1), id).await.unwrap();
    here.handed(500, &message((2, "db"), (1, "api")), SOON)
        .await;
    here.at(9000).sweep().await.unwrap();
    let entries = here.entries().await;
    assert_eq!(entries.len(), 7);
    let shown = format!("{entries:?}");
    assert!(!shown.contains("SECRET"), "{shown}");
}

/// Three messages with each kind of step, in both tables: one that was refused, one that was read here, and one from
/// another machine.
async fn with_each_step() -> (Here, [MessageId; 3]) {
    let mut here = Here::new().await;
    let refused = here
        .queue(START, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    let (full, large) = (Refusal::MailboxFull, Refusal::TooLarge);
    here.at(START + 1)
        .refused(&key(2), refused, full)
        .await
        .unwrap();
    here.at(START + 2)
        .refused(&key(2), refused, large)
        .await
        .unwrap();
    let sent = message((1, "web"), (1, "api"));
    let read = here.queue(START + 3, &sent, EXPIRY_MAX).await;
    here.handed(START + 4, &sent, EXPIRY_MAX).await;
    here.at(START + 5).accepted(&key(1), read).await.unwrap();
    let theirs = here
        .handed(START + 6, &message((2, "db"), (1, "api")), EXPIRY_MAX)
        .await;
    here.list(START + 7, "api").await;
    for (from, id) in [(1, read), (2, theirs)] {
        let store = here.at(START + 8);
        store.ack(&name("api"), &key(from), id).await.unwrap();
    }
    let receipt = Receipt {
        id: read,
        end: End::Acked,
    };
    here.at(START + 9).ended(&key(1), receipt).await.unwrap();
    here.is_whole().await;
    (here, [refused, read, theirs])
}

/// `bark log` shows what the two tables of messages say. Somebody who changes them leaves the chain as it is.
#[tokio::test]
async fn a_message_that_is_not_as_the_history_has_it_breaks_it() {
    for (table, number, change) in [
        ("outbox", 0, "from_session = 'api'"),
        ("outbox", 0, "to_session = 'other'"),
        ("outbox", 0, "queued_at = queued_at + 1"),
        ("outbox", 0, "queued_at = 'soon'"),
        ("outbox", 0, "held_for = NULL"),
        ("outbox", 0, "held_for = 'too_deep'"),
        ("outbox", 0, "reason = 'unpaired'"),
        ("outbox", 0, "reason = NULL"),
        ("outbox", 0, "state = 'acked'"),
        ("outbox", 0, "state = 'expired'"),
        ("outbox", 0, "state = 'queued', ended_at = NULL"),
        ("outbox", 0, "ended_at = NULL"),
        ("outbox", 0, "ended_at = ended_at + 1"),
        ("outbox", 0, "delivered_at = queued_at"),
        ("outbox", 1, "delivered_at = NULL"),
        ("outbox", 1, "delivered_at = delivered_at + 1"),
        ("outbox", 1, "from_session = 'other'"),
        ("inbox", 1, "listed_at = NULL"),
        ("inbox", 1, "listed_at = listed_at + 1"),
        ("inbox", 1, "state = 'expired'"),
        ("inbox", 1, "state = 'waiting', ended_at = NULL"),
        ("inbox", 2, "from_session = 'web'"),
        ("inbox", 2, "to_session = 'web'"),
        ("inbox", 2, "arrived_at = arrived_at + 1"),
        ("inbox", 2, "listed_at = NULL"),
        ("inbox", 2, "state = 'expired'"),
        ("inbox", 2, "ended_at = ended_at + 1"),
    ] {
        let (here, ids) = with_each_step().await;
        let id = ids[number];
        let sql = format!("UPDATE {table} SET {change} WHERE id = '{id}'");
        here.edited(&sql)
            .await
            .differs(id, Why::Changed, &sql)
            .await;
    }
    let (here, [refused, ..]) = with_each_step().await;
    let here = here.edited("UPDATE outbox SET state = 'acked'").await;
    let said = format!("message {refused} is not in `bark log` as the history has it");
    assert_eq!(here.check().await.broken.unwrap().to_string(), said);
}

/// The history shows that it was there.
#[tokio::test]
async fn a_message_that_was_taken_out_breaks_the_history() {
    for (table, number) in [("outbox", 0), ("outbox", 1), ("inbox", 1), ("inbox", 2)] {
        let (here, ids) = with_each_step().await;
        let id = ids[number];
        let sql = format!("DELETE FROM {table} WHERE id = '{id}'");
        let mut here = here.edited(&sql).await;
        here.differs(id, Why::Missing, &sql).await;
        // Until its steps go too.
        here.at(START + 29 * DAY - DAY / 2);
        here.differs(id, Why::Missing, &sql).await;
        here.at(START + 31 * DAY).sweep().await.unwrap();
        here.is_whole().await;
    }
    // One that waits is there, however old it is.
    let mut here = Here::new().await;
    let id = here
        .queue(START, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    let mut here = here.edited("DELETE FROM outbox").await;
    here.at(START + 100 * DAY);
    here.differs(id, Why::Missing, "one that waits").await;
    let said = format!("message {id} is in the history, but not in `bark log`");
    assert_eq!(here.check().await.broken.unwrap().to_string(), said);
}

#[tokio::test]
async fn a_message_that_was_put_in_breaks_the_history() {
    let new = "67e55044-10b1-426f-9247-bb680e5fe0c8";
    let sent = format!(
        "INSERT INTO outbox (id, from_session, to_machine, to_session, state, expires_at, queued_at, bytes, turn)
        SELECT '{new}', from_session, to_machine, to_session, 'queued', expires_at, queued_at, 5, 9
        FROM outbox LIMIT 1"
    );
    let came = format!(
        "INSERT INTO inbox (from_machine, id, mailbox, state, expires_at, from_session, to_session, arrived_at, bytes)
        SELECT from_machine, '{new}', mailbox, 'waiting', expires_at, from_session, to_session, arrived_at, 5
        FROM inbox LIMIT 1"
    );
    for sql in [sent, came] {
        let (here, _) = with_each_step().await;
        let here = here.edited(&sql).await;
        let id = new.parse().unwrap();
        here.differs(id, Why::Extra, &sql).await;
        let said = format!("message {new} is in `bark log`, but not in the history");
        assert_eq!(here.check().await.broken.unwrap().to_string(), said);
        // Also when old steps have been dropped: it is newer than those.
        let mut here = Here::new().await;
        for day in [0, 20] {
            here.fill([START + day * DAY]).await;
            let theirs = message((2, "db"), (1, "api"));
            here.handed(START + day * DAY, &theirs, EXPIRY_MAX).await;
        }
        here.at(START + 31 * DAY).sweep().await.unwrap();
        here.is_whole().await;
        let last = sql.replace("LIMIT 1", "ORDER BY position DESC LIMIT 1");
        let here = here.edited(&last).await;
        here.differs(id, Why::Extra, &last).await;
    }
}

/// Whoever empties both tables of the history leaves nothing that does not fit. The next message even writes a new
/// start. But the messages from before are still there.
#[tokio::test]
async fn an_emptied_history_is_broken_also_after_the_next_message() {
    let emptied = "DELETE FROM history; DELETE FROM history_ends";
    let mut here = Here::new().await;
    here.fill([START, START + 1]).await;
    let mut here = here.edited(emptied).await;
    assert_ne!(here.check().await.broken, None);
    here.fill([START + 2]).await;
    let first = here.store.tracks(&key(1), None, 9).await.unwrap()[0].id;
    here.differs(first, Why::Extra, emptied).await;
    // Without a message there is still the note of where it goes on: bark never leaves it out.
    let here = Here::new().await.edited(emptied).await;
    here.breaks_at(1, Why::Missing).await;
    // And with that put back as in a new bark, a mailbox may know of more steps.
    let mut here = Here::new().await;
    here.fill([START, START + 1]).await;
    let entered = here.store.enter(Path::new("/new"), None).await;
    entered.unwrap();
    let new = "DELETE FROM history; DELETE FROM outbox;
        UPDATE history_ends SET last = 0, last_hash = zeroblob(32)";
    let mut here = here.edited(new).await;
    here.breaks_at(1, Why::Missing).await;
    here.fill([START + 2]).await;
    here.breaks_at(2, Why::Missing).await;
}

#[tokio::test]
async fn ends_that_cannot_be_read_break_the_history() {
    for change in [
        "last = 'many'",
        "last = -5",
        "last = 9223372036854775807",
        "cut = 'none'",
        "cut = -1",
        "cut_at = 'soon'",
        "cut_hash = 1",
        "last_hash = x'07'",
        "gap = 'none'",
        "gap = -1",
        "gap = last + 1",
    ] {
        let sql = format!("UPDATE history_ends SET {change}");
        let here = Here::new().await.edited(&sql).await;
        assert_ne!(here.check().await.broken, None, "without a step: {change}");
        let mut here = Here::new().await;
        here.fill([START]).await;
        let here = here.edited(&sql).await;
        assert_ne!(here.check().await.broken, None, "with one: {change}");
    }
}

/// A check lets messages pass that an older bark forgot, up to a step that had been written by then. One that was not
/// written yet lets nothing pass, also not once there is such a step.
#[tokio::test]
async fn what_an_older_bark_forgot_cannot_be_ahead_of_the_history() {
    let mut here = Here::new().await;
    let gone = here
        .queue(START, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    here.fill([START + 1, START + 2]).await;
    let sql = "UPDATE history_ends SET gap = last + 1; DELETE FROM outbox WHERE position = 1";
    let mut here = here.edited(sql).await;
    here.breaks_at(3, Why::Last).await;
    here.fill([START + 3, START + 4]).await;
    here.differs(gone, Why::Missing, sql).await;
}

/// `bark log` says of a message that its time is over as soon as it is. The step comes with the next sweep.
#[tokio::test]
async fn a_message_that_ran_out_a_moment_ago_breaks_nothing() {
    let mut here = Here::new().await;
    here.queue(START, &message((1, "web"), (2, "db")), SOON)
        .await;
    here.handed(START, &message((2, "db"), (1, "api")), SOON)
        .await;
    here.at(START + DAY);
    here.is_whole().await;
    here.store.sweep().await.unwrap();
    here.is_whole().await;
}

/// The other machine never says how the one ended, and never hears how the other did. So both stay, long after
/// their steps are gone.
#[tokio::test]
async fn messages_that_outlive_their_steps_break_nothing() {
    let mut here = Here::new().await;
    let sent = here
        .queue(START, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    let full = Refusal::MailboxFull;
    // Held back for the last time long after the step.
    for day in [0, 20] {
        let store = here.at(START + day * DAY + 1);
        store.refused(&key(2), sent, full).await.unwrap();
    }
    let store = here.at(START + 25 * DAY);
    store.accepted(&key(2), sent).await.unwrap();
    let theirs = here
        .handed(
            START + 25 * DAY,
            &message((2, "db"), (1, "api")),
            EXPIRY_MAX,
        )
        .await;
    here.list(START + 26 * DAY, "api").await;
    let store = here.at(START + 27 * DAY);
    store.ack(&name("api"), &key(2), theirs).await.unwrap();
    for day in 28..70 {
        // Something happens each day.
        here.fill([START + day * DAY]).await;
        here.is_whole().await;
        here.at(START + day * DAY + 1).sweep().await.unwrap();
        here.is_whole().await;
    }
    let left = here.store.tracks(&key(1), None, 99).await.unwrap();
    assert!(
        [sent, theirs]
            .iter()
            .all(|id| left.iter().any(|it| it.id == *id))
    );
    let entries = here.entries().await;
    assert!(entries.iter().all(|it| it.id != sent.to_string()));
}

/// It ends in the mailbox. Its sender's side hears of that days later, and is kept for longer, without an end in the
/// history.
#[tokio::test]
async fn a_message_here_that_ended_in_a_mailbox_that_forgot_it_breaks_nothing() {
    let mut here = Here::new().await;
    let sent = message((1, "web"), (1, "api"));
    let id = here.queue(START, &sent, EXPIRY_MAX).await;
    here.handed(START, &sent, EXPIRY_MAX).await;
    here.at(START).accepted(&key(1), id).await.unwrap();
    here.at(START + DAY)
        .ack(&name("api"), &key(1), id)
        .await
        .unwrap();
    let receipt = Receipt {
        id,
        end: End::Acked,
    };
    here.at(START + 5 * DAY)
        .ended(&key(1), receipt)
        .await
        .unwrap();
    here.at(START + 5 * DAY)
        .confirmed(&key(1), id)
        .await
        .unwrap();
    for day in 28..40 {
        here.at(START + day * DAY).sweep().await.unwrap();
        here.is_whole().await;
    }
    assert_eq!(here.store.tracks(&key(1), None, 9).await.unwrap(), []);
}

/// What a bark that comes after an older one does with the steps of messages that are gone.
fn sets_the_gap() -> &'static str {
    let mut all = Store::migrations().iter();
    let its = all.find(|sql| sql.contains("ADD COLUMN gap")).unwrap();
    its.split_once(';').unwrap().1
}

/// The node stopped before the outbox had it as delivered, and somebody read it first when it was back. Then the step that
/// ended it is the older one of the two, and is dropped first. An older bark then forgot the message in the mailbox.
#[tokio::test]
async fn a_message_here_that_was_read_before_it_was_noted_as_delivered_breaks_nothing() {
    let own = key(1);
    let mut here = Here::new().await;
    let sent = message((1, "web"), (1, "api"));
    let id = here.queue(START, &sent, EXPIRY_MAX).await;
    here.handed(START, &sent, EXPIRY_MAX).await;
    let store = here.at(START + DAY);
    store.ack(&name("api"), &own, id).await.unwrap();
    let store = here.at(START + 3 * DAY);
    store.accepted(&own, id).await.unwrap();
    store.ended(&own, receipt(id, End::Acked)).await.unwrap();
    store.confirmed(&own, id).await.unwrap();
    assert_eq!(here.kinds().await, ["queued", "acked", "delivered"]);
    here.at(START + 32 * DAY).sweep().await.unwrap();
    assert_eq!(here.kinds().await, ["delivered"]);
    here.is_whole().await;
    let update = sets_the_gap();
    let mut here = here.edited(&format!("DELETE FROM inbox; {update}")).await;
    here.is_whole().await;
    here.at(START + 33 * DAY).sweep().await.unwrap();
    assert_eq!(here.entries().await, []);
    here.is_whole().await;
}

/// The clock was ahead for a while. The history keeps what it said, and the sweep sets the other tables right.
#[tokio::test]
async fn a_clock_that_was_ahead_breaks_nothing() {
    for ahead in [DAY / 24, 3 * DAY, 400 * DAY] {
        let mut here = Here::new().await;
        let wrong = START + ahead;
        let open = here
            .queue(wrong, &message((1, "web"), (2, "db")), EXPIRY_MAX)
            .await;
        here.at(wrong + 1).accepted(&key(2), open).await.unwrap();
        let read = here
            .handed(wrong + 2, &message((2, "db"), (1, "api")), EXPIRY_MAX)
            .await;
        here.list(wrong + 3, "api").await;
        here.at(wrong + 4)
            .ack(&name("api"), &key(2), read)
            .await
            .unwrap();
        here.at(wrong + 4).confirmed(&key(2), read).await.unwrap();
        here.is_whole().await;
        // It is right again.
        here.at(START).sweep().await.unwrap();
        here.is_whole().await;
        for hour in (1..70 * 24).step_by(5) {
            let now = START + hour * DAY / 24;
            if hour % 24 == 1 {
                here.fill([now]).await;
            }
            here.at(now).sweep().await.unwrap();
            let broken = here.check().await.broken;
            assert_eq!(broken, None, "{ahead} ahead, after {hour} hours");
        }
    }
}

/// Nothing says so but the row: an end has a time, and an end that nobody noted is none.
#[tokio::test]
async fn an_open_message_with_the_state_of_an_ended_one_breaks_the_history() {
    for (table, id) in [("outbox", 0), ("inbox", 1)] {
        let mut here = Here::new().await;
        let sent = message((1, "web"), (2, "db"));
        let came = message((2, "db"), (1, "api"));
        let ids = [
            here.queue(START, &sent, EXPIRY_MAX).await,
            here.handed(START, &came, EXPIRY_MAX).await,
        ];
        let sql = format!("UPDATE {table} SET state = 'acked'");
        let here = here.edited(&sql).await;
        here.differs(ids[id], Why::Changed, &sql).await;
    }
}

/// It never came into the mailbox, so its end is the outbox's own.
#[tokio::test]
async fn the_end_of_a_message_here_that_was_refused_is_compared() {
    for change in ["ended_at = ended_at + 1", "reason = 'unpaired'"] {
        let mut here = Here::new().await;
        let id = here
            .queue(START, &message((1, "web"), (1, "api")), EXPIRY_MAX)
            .await;
        let store = here.at(START + 1);
        store.refused(&key(1), id, Refusal::TooLarge).await.unwrap();
        here.is_whole().await;
        let sql = format!("UPDATE outbox SET {change}");
        let here = here.edited(&sql).await;
        here.differs(id, Why::Changed, &sql).await;
    }
}

/// Whatever the clock says meanwhile: it is missed until its steps are dropped.
#[tokio::test]
async fn a_message_that_was_taken_out_is_missed_as_long_as_its_steps_are_there() {
    let mut here = Here::new().await;
    let id = here
        .queue(START, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    let store = here.at(START);
    store.refused(&key(2), id, Refusal::TooLarge).await.unwrap();
    let mut here = here.edited("DELETE FROM outbox").await;
    for at in [START, START + 30 * DAY - 1, START - DAY, START + 90 * DAY] {
        here.at(at);
        here.differs(id, Why::Missing, &at.to_string()).await;
    }
    here.at(START + 30 * DAY).sweep().await.unwrap();
    assert_eq!(here.entries().await, []);
    here.is_whole().await;
}

/// Its own time and those of its steps are not the same then. It stays as long as its steps, without a text, and not for
/// ever. The worst is a clock that was not quite 30 days ahead: that time is over before a later step is old enough to
/// take it along, and has to be 30 days old itself.
#[tokio::test]
async fn a_message_from_a_clock_that_was_wrong_goes_with_its_steps() {
    // How far the clock was off when the message ended, and at one sweep later.
    for (off, later) in [
        (DAY / 2, 0),
        (2 * DAY, 0),
        (29 * DAY, 0),
        (4000 * DAY, 0),
        (0, 2 * DAY),
        (0, 20 * DAY),
        (0, 20_000 * DAY),
    ] {
        let mut here = Here::new().await;
        let wrong = START + off;
        let id = here
            .queue(wrong, &message((1, "web"), (2, "db")), EXPIRY_MAX)
            .await;
        here.at(wrong).accepted(&key(2), id).await.unwrap();
        let end = receipt(id, End::Acked);
        here.at(wrong + 5).ended(&key(2), end).await.unwrap();
        here.at(START + DAY / 24 - later).sweep().await.unwrap();
        here.is_whole().await;
        let case = format!("{off} ahead, later {later} behind");
        for hour in (2..60 * 24).step_by(4) {
            let now = START + hour * DAY / 24;
            if hour % 24 == 6 {
                here.fill([now]).await;
            }
            here.at(now).sweep().await.unwrap();
            let broken = here.check().await.broken;
            assert_eq!(broken, None, "{case}, after {hour} hours");
        }
        let entries = here.entries().await;
        assert!(entries.iter().all(|it| it.id != id.to_string()), "{case}");
        let left = here.store.tracks(&key(1), Some(id), 9).await.unwrap();
        assert_eq!(left, [], "{case}");
    }
}

/// The clock was ahead only for the second of the two, whose steps are there for two days more.
#[tokio::test]
async fn a_message_that_stays_with_its_steps_keeps_no_other() {
    let mut here = Here::new().await;
    let mut ids = Vec::new();
    for at in [START, START + 2 * DAY] {
        let sent = message((1, "web"), (2, "db"));
        let id = here.queue(at, &sent, EXPIRY_MAX).await;
        let store = here.at(at);
        store.refused(&key(2), id, Refusal::TooLarge).await.unwrap();
        ids.push(id);
    }
    here.at(START + DAY / 24).sweep().await.unwrap();
    here.at(START + 30 * DAY + DAY / 24).sweep().await.unwrap();
    let mut are_there = Vec::new();
    for id in ids {
        let tracks = here.store.tracks(&key(1), Some(id), 9).await.unwrap();
        are_there.push(!tracks.is_empty());
    }
    assert_eq!(are_there, [false, true]);
    here.is_whole().await;
}

/// An older bark forgot a message by its own time, also when its steps were still there.
#[tokio::test]
async fn what_an_older_bark_forgot_too_early_breaks_nothing() {
    let update = sets_the_gap();
    for (table, from, to, is_missed) in [
        ("outbox", 1, 2, false),
        ("outbox", 1, 2, true),
        ("inbox", 2, 1, false),
        ("inbox", 2, 1, true),
    ] {
        let mut here = Here::new().await;
        let message = || message((from, "web"), (to, "api"));
        let mut ids = Vec::new();
        for at in START..START + 3 {
            ids.push(match from {
                1 => here.queue(at, &message(), EXPIRY_MAX).await,
                _ => here.handed(at, &message(), EXPIRY_MAX).await,
            });
        }
        // The one in the middle is gone, and then the new bark comes.
        let forgets = format!("DELETE FROM {table} WHERE id = '{}'", ids[1]);
        let changes = format!("{forgets}; {update}");
        if is_missed {
            let sql = format!("{changes}; DELETE FROM {table} WHERE id = '{}'", ids[2]);
            here.edited(&sql)
                .await
                .differs(ids[2], Why::Missing, &sql)
                .await;
            continue;
        }
        let mut here = here.edited(&changes).await;
        here.is_whole().await;
        // Each step writes the row anew that says how far it goes.
        here.fill([START + 4]).await;
        here.is_whole().await;
    }
    // Where none was forgotten too early, each one is missed.
    let mut here = Here::new().await;
    let id = message((1, "web"), (2, "db"));
    let id = here.queue(START, &id, EXPIRY_MAX).await;
    let here = here.edited(&format!("{update}; DELETE FROM outbox")).await;
    here.differs(id, Why::Missing, "after the update").await;
}

/// The node may stop after each step, also between the two sides of a message between two sessions here.
#[tokio::test]
async fn a_message_here_whose_outbox_did_not_hear_of_it_breaks_nothing() {
    let own = key(1);
    // It runs out in both, a moment later in the mailbox. Then that hears what the other said.
    let mut here = Here::new().await;
    let sent = message((1, "web"), (1, "api"));
    let id = here.queue(START, &sent, SOON).await;
    here.handed(START + 5, &sent, SOON).await;
    here.is_whole().await;
    here.at(START + 1000).sweep().await.unwrap();
    here.is_whole().await;
    here.at(START + 1005).sweep().await.unwrap();
    here.is_whole().await;
    here.store
        .ended(&own, receipt(id, End::Expired))
        .await
        .unwrap();
    here.is_whole().await;

    // It was read and acknowledged.
    let mut here = Here::new().await;
    let id = here.queue(START, &sent, EXPIRY_MAX).await;
    here.handed(START + 1, &sent, EXPIRY_MAX).await;
    here.list(START + 2, "api").await;
    let store = here.at(START + 3);
    store.ack(&name("api"), &own, id).await.unwrap();
    here.is_whole().await;
    let store = here.at(START + 4);
    store.ended(&own, receipt(id, End::Acked)).await.unwrap();
    here.is_whole().await;
    // And nobody can say so of one that still waits there.
    for (is_read, sql) in [
        (false, "state = 'acked', ended_at = queued_at"),
        (
            true,
            "state = 'acked', ended_at = queued_at, delivered_at = queued_at",
        ),
    ] {
        let mut here = Here::new().await;
        here.queue(START, &sent, EXPIRY_MAX).await;
        here.handed(START, &sent, EXPIRY_MAX).await;
        if is_read {
            here.at(START).accepted(&own, id).await.unwrap();
        }
        here.is_whole().await;
        let here = here.edited(&format!("UPDATE outbox SET {sql}")).await;
        here.differs(id, Why::Changed, sql).await;
    }

    // The limit for answers was lowered meanwhile, so it is refused, and waits in the mailbox all the same.
    let mut here = Here::new().await;
    here.queue(START, &sent, EXPIRY_MAX).await;
    here.handed(START, &sent, EXPIRY_MAX).await;
    let store = here.at(START + 1);
    store.refused(&own, id, Refusal::TooDeep).await.unwrap();
    here.is_whole().await;
}

/// The other mailbox has no step of it before somebody lists it, but the outbox knows that it is there.
#[tokio::test]
async fn a_message_here_that_was_taken_out_before_it_was_read_breaks_the_history() {
    let mut here = Here::new().await;
    let sent = message((1, "web"), (1, "api"));
    let id = here.queue(START, &sent, EXPIRY_MAX).await;
    here.handed(START, &sent, EXPIRY_MAX).await;
    here.at(START).accepted(&key(1), id).await.unwrap();
    here.is_whole().await;
    let here = here.edited("DELETE FROM inbox").await;
    here.differs(id, Why::Missing, "lost").await;
}

#[tokio::test]
async fn a_message_here_with_other_names_in_its_mailbox_breaks_the_history() {
    for change in ["from_session = 'boss'", "to_session = 'other'"] {
        let mut here = Here::new().await;
        let sent = message((1, "web"), (1, "api"));
        let id = here.queue(START, &sent, EXPIRY_MAX).await;
        here.handed(START, &sent, EXPIRY_MAX).await;
        here.is_whole().await;
        let here = here.edited(&format!("UPDATE inbox SET {change}")).await;
        here.differs(id, Why::Changed, change).await;
    }
}

/// Also long after the first steps were dropped, when a message without any is no fault by itself.
#[tokio::test]
async fn a_row_that_the_database_would_not_write_breaks_the_history() {
    let says = "a message in `bark log` has an id that is none";
    for table in ["outbox", "inbox"] {
        for (change, said) in [
            ("position = 0", None),
            ("position = -5", None),
            ("id = 'none'", Some(says)),
            ("id = x'00ff'", Some(says)),
            ("id = ''", Some(says)),
        ] {
            let mut here = Here::new().await;
            for day in [0, 20] {
                here.fill([START + day * DAY]).await;
                let theirs = message((2, "db"), (1, "api"));
                here.handed(START + day * DAY, &theirs, EXPIRY_MAX).await;
            }
            here.at(START + 31 * DAY).sweep().await.unwrap();
            here.is_whole().await;
            let sql = format!(
                "UPDATE {table} SET {change} WHERE position = (SELECT min(position) FROM {table})"
            );
            let broken = here.edited(&sql).await.check().await.broken;
            let broken = broken.unwrap_or_else(|| panic!("{sql} is not found"));
            assert_eq!(broken.message.is_none(), said.is_some(), "{sql}");
            assert!(said.is_none_or(|said| broken.to_string() == said), "{sql}");
        }
    }
}

/// An older bark knows no message in what is wrong, and says the number of a step.
#[tokio::test]
async fn an_older_bark_hears_a_step_of_the_message() {
    let (here, [_, read, theirs]) = with_each_step().await;
    let first = |entries: &[Entry], id: MessageId| {
        let of_it = entries.iter().find(|it| it.id == id.to_string());
        of_it.unwrap().position
    };
    let entries = here.entries().await;
    for id in [read, theirs] {
        let sql =
            format!("DELETE FROM outbox WHERE id = '{id}'; DELETE FROM inbox WHERE id = '{id}'");
        let (here, ids) = with_each_step().await;
        let which = [read, theirs].iter().position(|it| *it == id).unwrap();
        let id = ids[which + 1];
        let sql = sql.replace(&[read, theirs][which].to_string(), &id.to_string());
        let position = here
            .edited(&sql)
            .await
            .check()
            .await
            .broken
            .unwrap()
            .position;
        assert_eq!(position, first(&entries, [read, theirs][which]));
    }
}

#[derive(Debug, Clone)]
enum Happens {
    Send {
        here: bool,
        hours: u64,
    },
    /// What the node does for the messages between two sessions here. It stops after so many writes.
    Deliver {
        writes: usize,
    },
    /// What the other machine says of the oldest one that waits for it, or of any.
    Accepts,
    Refuses(Refusal),
    Ended {
        which: usize,
        end: End,
    },
    Arrives {
        hours: u64,
    },
    List,
    Ack {
        which: usize,
    },
    Confirms,
    Sweep,
    /// The time goes on, or the clock is set.
    Clock {
        hours: i64,
    },
}

fn happens() -> impl Strategy<Value = Happens> {
    let hours = || prop_oneof![Just(1_u64), Just(24), Just(24 * 8), Just(24 * 30)];
    let end = prop_oneof![Just(End::Acked), Just(End::Expired), Just(End::Refused)];
    let clock = prop_oneof![
        4 => prop_oneof![Just(1_i64), Just(24), Just(24 * 8), Just(24 * 29), Just(24 * 31)],
        1 => prop_oneof![Just(-1_i64), Just(-24 * 2), Just(-24 * 25), Just(-24 * 400), Just(24 * 400)],
    ];
    prop_oneof![
        6 => (any::<bool>(), hours()).prop_map(|(here, hours)| Happens::Send { here, hours }),
        6 => (0..12_usize).prop_map(|writes| Happens::Deliver { writes }),
        2 => Just(Happens::Accepts),
        1 => Just(Happens::Refuses(Refusal::MailboxFull)),
        1 => Just(Happens::Refuses(Refusal::TooLarge)),
        2 => (0..9_usize, end).prop_map(|(which, end)| Happens::Ended { which, end }),
        3 => hours().prop_map(|hours| Happens::Arrives { hours }),
        2 => Just(Happens::List),
        4 => (0..9_usize).prop_map(|which| Happens::Ack { which }),
        1 => Just(Happens::Confirms),
        5 => Just(Happens::Sweep),
        5 => clock.prop_map(|hours| Happens::Clock { hours }),
    ]
}

impl Here {
    async fn deliver(&mut self, writes: usize) {
        let own = key(1);
        let mut left = writes;
        let mut goes_on = || {
            left = left.saturating_sub(1);
            left > 0
        };
        for offer in self.store.offered(&own, 9).await.unwrap() {
            let sent = offer.message.verify().unwrap();
            let received = self
                .store
                .receive(&own, &own, &sent, offer.expires_in, &LIMITS);
            assert_eq!(received.await.unwrap(), Received::Accepted);
            self.is_whole().await;
            if !goes_on() {
                return;
            }
            self.store.accepted(&own, offer.id).await.unwrap();
            self.is_whole().await;
            if !goes_on() {
                return;
            }
        }
        for receipt in self.store.receipts(&own, 9).await.unwrap() {
            self.store.ended(&own, receipt).await.unwrap();
            self.is_whole().await;
            if !goes_on() {
                return;
            }
            self.store.confirmed(&own, receipt.id).await.unwrap();
            self.is_whole().await;
        }
    }

    async fn happens(
        &mut self,
        what: Happens,
        sent: &mut Vec<MessageId>,
        came: &mut Vec<(u8, MessageId)>,
    ) {
        let hours = |hours: u64| Duration::from_secs(hours * 60 * 60);
        let other = key(2);
        match what {
            Happens::Send {
                here,
                hours: number,
            } => {
                let to = if here { (1, "api") } else { (2, "db") };
                let message = message((1, "web"), to);
                let id = message.message().id;
                self.store
                    .queue(from_ref(&message), hours(number))
                    .await
                    .unwrap();
                if here {
                    came.push((1, id))
                } else {
                    sent.push(id)
                }
            }
            Happens::Deliver { writes } => self.deliver(writes).await,
            Happens::Accepts | Happens::Refuses(_) => {
                let Some(offer) = self.store.offered(&other, 1).await.unwrap().pop() else {
                    return;
                };
                let done = match what {
                    Happens::Refuses(why) => self.store.refused(&other, offer.id, why).await,
                    _ => self.store.accepted(&other, offer.id).await,
                };
                done.unwrap();
            }
            Happens::Ended { which, end } => {
                if let Some(id) = sent.get(which) {
                    self.store.ended(&other, receipt(*id, end)).await.unwrap();
                }
            }
            Happens::Arrives { hours: number } => {
                let message = message((2, "db"), (1, "api"));
                came.push((2, message.message().id));
                let received = self.store.handed(&message, hours(number), &LIMITS).await;
                assert_eq!(received.unwrap(), Received::Accepted);
            }
            Happens::List => {
                self.store.mailbox(&name("api"), Part::ALL).await.unwrap();
            }
            Happens::Ack { which } => {
                if let Some((from, id)) = came.get(which) {
                    let acked = self.store.ack(&name("api"), &key(*from), *id).await;
                    acked.unwrap();
                }
            }
            Happens::Confirms => {
                for receipt in self.store.receipts(&other, 9).await.unwrap() {
                    self.store.confirmed(&other, receipt.id).await.unwrap();
                }
            }
            Happens::Sweep => self.store.sweep().await.unwrap(),
            Happens::Clock { hours } => {
                let hour = DAY as i64 / 24;
                let now = self.clock.load(Ordering::Relaxed);
                self.at(now.saturating_add_signed(hours * hour).max(START));
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: Some(Box::new(FileFailurePersistence::Direct(
            "proptest-regressions/history.txt",
        ))),
        ..ProptestConfig::with_cases(cases())
    })]

    /// Each message is known by the clock of that moment, and by where the node stopped.
    #[test]
    fn whatever_the_clock_does_and_wherever_the_node_stops_the_history_is_whole(
        all in prop::collection::vec(happens(), 1..80)
    ) {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        runtime.build().unwrap().block_on(async {
            let mut here = Here::new().await;
            here.at(START + 1000 * DAY);
            // Its mailbox stays, however much time goes by.
            here.enter().await;
            let (mut sent, mut came) = (Vec::new(), Vec::new());
            for what in all {
                here.happens(what, &mut sent, &mut came).await;
                here.is_whole().await;
            }
        });
    }
}

/// Few by default: this runs before every push.
fn cases() -> u32 {
    let cases = std::env::var("PROPTEST_CASES").ok();
    cases.and_then(|cases| cases.parse().ok()).unwrap_or(32)
}

/// bark had no history at first. A message from then has no steps, and that is no fault.
#[tokio::test]
async fn a_message_from_before_the_history_needs_no_steps() {
    let first = 1_798_070_400_000_u64;
    for (at, is_whole) in [(first - 1, true), (first, false)] {
        let mut here = Here::new().await;
        let id = here
            .queue(at, &message((1, "web"), (2, "db")), EXPIRY_MAX)
            .await;
        let sql = "DELETE FROM history;
            UPDATE history_ends SET last = 0, last_hash = zeroblob(32)";
        let mut here = here.edited(sql).await;
        here.at(at);
        match is_whole {
            true => here.is_whole().await,
            false => {
                here.differs(id, Why::Extra, "the first with a history")
                    .await
            }
        }
    }
}
