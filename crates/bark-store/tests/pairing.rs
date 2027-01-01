//! Which machines this one is paired with, the invite, and what waits when a pairing ends.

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
    Acked, Change, Limits, Notice, Paired, Pairing, PairingNews, Part, Partner, Reason, Receipt,
    Received, Renamed, Sent, Step, Store, StoreKey,
};
use tempfile::TempDir;
use turso::{Builder, EncryptionOpts, Value};

const LIMITS: Limits = Limits {
    message_bytes: 100,
    mailbox_messages: 1000,
};
const SOON: Duration = Duration::from_millis(1000);
const MINUTE: u64 = 60 * 1000;
const DAY: u64 = 24 * 60 * MINUTE;
/// Any day that is not the first one.
const START: u64 = 25_000 * DAY;
const SECRET: [u8; 16] = *b"0123456789abcdef";
const DONE: Pairing = Pairing::Done { before: None };

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn key(machine: u8) -> MachineKey {
    SigningKey::from_bytes(&[machine; 32]).machine_key()
}

/// With this signing key and this link key.
fn partner_with(machine: u8, link: u8) -> Partner {
    Partner {
        machine: key(machine),
        link: [link; 32],
        address: "192.0.2.7:4500".parse().unwrap(),
    }
}

fn partner(machine: u8) -> Partner {
    partner_with(machine, machine)
}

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

/// Machine 1 with the mailbox `web`, and a clock that stands still, in milliseconds.
struct Here {
    store: Store,
    clock: Arc<AtomicU64>,
    path: PathBuf,
    _folder: TempDir,
}

impl Here {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let clock = Arc::new(AtomicU64::new(START));
        let reads = Arc::clone(&clock);
        let store = Store::open(&path, &StoreKey::from_bytes(&[7; 32])).await;
        let mut store = store.unwrap().with_clock(move || {
            SystemTime::UNIX_EPOCH + Duration::from_millis(reads.load(Ordering::Relaxed))
        });
        store.enter(Path::new("/web"), None).await.unwrap();
        Self {
            store,
            clock,
            path,
            _folder: folder,
        }
    }

    fn at(&mut self, time: u64) -> &mut Store {
        self.clock.store(time, Ordering::Relaxed);
        &mut self.store
    }

    async fn invite(&mut self, label: &str) {
        let invited = self.store.invite(&label.parse().unwrap(), &SECRET).await;
        invited.unwrap();
    }

    async fn spend(&mut self, secret: &[u8; 16], partner: &Partner) -> Pairing {
        self.store.spend(&key(1), secret, partner).await.unwrap()
    }

    async fn pair(&mut self, label: &str, partner: &Partner) -> Pairing {
        let label = label.parse().unwrap();
        self.store.pair(&key(1), &label, partner).await.unwrap()
    }

    /// The link key that it had.
    async fn unpair(&mut self, label: &str) -> Option<[u8; 32]> {
        self.store.unpair(&label.parse().unwrap()).await.unwrap()
    }

    async fn paired(&self) -> Vec<(String, Partner)> {
        let paired = self.store.machines().await.unwrap().into_iter();
        paired
            .map(|Paired { label, partner, .. }| (label.to_string(), partner))
            .collect()
    }

    async fn queue(&mut self, message: &Verified) -> MessageId {
        let queued = self.store.queue(from_ref(message), EXPIRY_MAX).await;
        queued.unwrap();
        message.message().id
    }

    async fn handed(&mut self, message: &Verified) -> Received {
        let received = self.store.handed(message, EXPIRY_MAX, &LIMITS).await;
        received.unwrap()
    }

    async fn inbox(&mut self) -> Vec<MessageId> {
        let page = self.store.mailbox(&name("web"), Part::ALL).await.unwrap();
        let ids = page.messages.iter().map(|waiting| waiting.message.id);
        ids.collect()
    }

    async fn notices(&mut self) -> Vec<Notice> {
        let notices = self.store.notices(&name("web"), usize::MAX).await;
        notices.unwrap().notices
    }

    /// The kind, the reason, the link key and the label of each row about a pairing.
    async fn noted(&self) -> Vec<[String; 4]> {
        assert_eq!(self.store.check(&key(1)).await.unwrap().broken, None);
        let entries = self.store.history().await.unwrap().into_iter();
        let pairings = entries.filter(|entry| entry.kind.ends_with("paired"));
        let row = |entry: bark_store::Entry| [entry.kind, entry.reason, entry.id, entry.to];
        pairings.map(row).collect()
    }
}

fn row(kind: &str, reason: &str, link: u8, label: &str) -> [String; 4] {
    let link = format!("{link:02x}").repeat(32);
    [kind.into(), reason.into(), link, label.into()]
}

#[tokio::test]
async fn who_has_the_secret_is_paired_and_may_ask_again() {
    let mut here = Here::new().await;
    here.invite("nook").await;
    assert_eq!(here.paired().await, []);
    assert_eq!(here.spend(&SECRET, &partner(2)).await, DONE);
    assert_eq!(here.paired().await, [("nook".into(), partner(2))]);

    let moved = Partner {
        address: "[2001:db8::7]:4600".parse().unwrap(),
        ..partner(2)
    };
    here.at(START + 9 * MINUTE);
    assert_eq!(here.spend(&SECRET, &moved).await, DONE);
    let paired = here.store.machines().await.unwrap();
    assert_eq!(paired.len(), 1);
    assert_eq!(paired[0].partner, moved);
    assert_eq!(paired[0].since, i64::try_from(START).unwrap());
    assert_eq!(here.noted().await, [row("paired", "", 2, "nook")]);
}

#[tokio::test]
async fn nobody_else_is_paired() {
    let mut here = Here::new().await;
    assert_eq!(
        here.spend(&SECRET, &partner(2)).await,
        Pairing::WrongSecret,
        "there is no invite"
    );
    here.invite("nook").await;
    let wrong = here.spend(&[0; 16], &partner(2)).await;
    assert_eq!(wrong, Pairing::WrongSecret);
    assert_eq!(here.paired().await, []);

    assert_eq!(here.spend(&SECRET, &partner(2)).await, DONE);
    // One of the two keys is not enough.
    for other in [partner(3), partner_with(2, 3), partner_with(3, 2)] {
        let used = here.spend(&SECRET, &other).await;
        assert_eq!(used, Pairing::Used, "{other:?}");
    }
    let wrong = here.spend(&[0; 16], &partner(2)).await;
    assert_eq!(wrong, Pairing::WrongSecret, "also the machine itself");
    assert_eq!(here.paired().await, [("nook".into(), partner(2))]);
}

#[tokio::test]
async fn an_invite_ends() {
    let mut here = Here::new().await;
    here.invite("nook").await;
    here.at(START + 10 * MINUTE);
    assert_eq!(here.spend(&SECRET, &partner(2)).await, Pairing::TooOld);
    here.at(START + 10 * MINUTE - 1);
    assert_eq!(here.spend(&SECRET, &partner(2)).await, DONE);
    here.store.invite_ended().await.unwrap();
    let again = here.spend(&SECRET, &partner(2)).await;
    assert_eq!(again, Pairing::WrongSecret);
    assert_eq!(here.paired().await, [("nook".into(), partner(2))]);

    here.invite("attic").await;
    let (label, newer) = ("nano".parse().unwrap(), [5; 16]);
    here.store.invite(&label, &newer).await.unwrap();
    let old = here.spend(&SECRET, &partner(3)).await;
    assert_eq!(old, Pairing::WrongSecret, "there is only one");
    assert_eq!(here.spend(&newer, &partner(3)).await, DONE);
    assert_eq!(here.paired().await[0].0, "nano");
}

#[tokio::test]
async fn the_sweep_drops_an_old_invite() {
    let mut here = Here::new().await;
    here.invite("nook").await;
    here.at(START + 10 * MINUTE).sweep().await.unwrap();
    here.at(START);
    let gone = here.spend(&SECRET, &partner(2)).await;
    assert_eq!(gone, Pairing::WrongSecret);

    // The clock was a day ahead.
    here.at(START + DAY);
    here.invite("nook").await;
    here.pair("attic", &partner(3)).await;
    here.at(START).sweep().await.unwrap();
    let paired = here.store.machines().await.unwrap();
    assert_eq!(paired[0].since, i64::try_from(START).unwrap());
    here.at(START + 10 * MINUTE);
    assert_eq!(here.spend(&SECRET, &partner(2)).await, Pairing::TooOld);
}

/// A copy of this machine's folder. Its messages would pass for those of the sessions here.
#[tokio::test]
async fn a_machine_with_our_own_key_is_not_paired() {
    let mut here = Here::new().await;
    here.invite("nook").await;
    let copy = partner_with(1, 2);
    assert_eq!(here.spend(&SECRET, &copy).await, Pairing::Itself);
    assert_eq!(here.pair("nook", &copy).await, Pairing::Itself);
    assert_eq!(here.paired().await, []);
    assert_eq!(here.spend(&SECRET, &partner(2)).await, DONE);
}

/// The signing key is the machine: only the same one replaces a pairing.
#[tokio::test]
async fn each_way_to_pair_with_somebody_who_seems_known() {
    for (label, machine, link, expected) in [
        ("nook", 2, 2, DONE),
        ("nano", 2, 2, DONE),
        (
            "nook",
            2,
            4,
            Pairing::Done {
                before: Some([2; 32]),
            },
        ),
        (
            "nano",
            2,
            4,
            Pairing::Done {
                before: Some([2; 32]),
            },
        ),
        ("nook", 4, 2, Pairing::Taken("nook".parse().unwrap())),
        ("nano", 4, 2, Pairing::Taken("nook".parse().unwrap())),
        ("nook", 4, 4, Pairing::Taken("nook".parse().unwrap())),
        ("nano", 4, 4, DONE),
        // With what the other pairing has.
        ("attic", 2, 2, Pairing::Taken("attic".parse().unwrap())),
        ("nook", 2, 3, Pairing::Taken("attic".parse().unwrap())),
    ] {
        for invited in [true, false] {
            let what = format!("{label} {machine} {link} {invited}");
            let mut here = Here::new().await;
            here.pair("nook", &partner(2)).await;
            here.pair("attic", &partner(3)).await;
            let waits = here.queue(&message((1, "web"), (2, "db"))).await;
            let before = here.paired().await;
            let noted = here.noted().await.len();

            let new = partner_with(machine, link);
            let pairing = match invited {
                true => {
                    here.invite(label).await;
                    here.spend(&SECRET, &new).await
                }
                false => here.pair(label, &new).await,
            };
            assert_eq!(pairing, expected, "{what}");
            let mut after = before.clone();
            if let Pairing::Done { .. } = expected {
                after.retain(|(_, old)| old.machine != new.machine);
                after.push((label.into(), new));
                after.sort_by(|one, other| one.0.cmp(&other.0));
            }
            assert_eq!(here.paired().await, after, "{what}");
            let sent = here.store.sent(waits).await.unwrap();
            assert_eq!(sent, Some(Sent::Queued), "{what}: nothing ends by itself");

            let mut rows = Vec::new();
            if before != after {
                let again = if machine == 2 { "again" } else { "" };
                rows.push(row("paired", again, link, label));
            }
            assert_eq!(here.noted().await[noted..], rows, "{what}");
        }
    }
}

#[tokio::test]
async fn a_new_machine_gets_the_old_name_after_the_old_pairing_ended() {
    let mut here = Here::new().await;
    here.pair("nook", &partner(2)).await;
    here.invite("nook").await;
    let taken = Pairing::Taken("nook".parse().unwrap());
    assert_eq!(here.spend(&SECRET, &partner(4)).await, taken);
    assert_eq!(here.unpair("nook").await, Some([2; 32]));
    assert_eq!(
        here.spend(&SECRET, &partner(4)).await,
        DONE,
        "the same code"
    );
    assert_eq!(here.paired().await, [("nook".into(), partner(4))]);
    let rows = [
        row("paired", "", 2, "nook"),
        row("unpaired", "", 2, "nook"),
        row("paired", "", 4, "nook"),
    ];
    assert_eq!(here.noted().await, rows);
    let entries = here.store.history().await.unwrap();
    let machines: Vec<_> = entries.iter().map(|entry| entry.machine.as_str()).collect();
    assert_eq!(machines, [2, 2, 4].map(|machine| key(machine).to_string()));
}

#[tokio::test]
async fn unpairing_ends_what_waits_for_that_machine() {
    let mut here = Here::new().await;
    assert_eq!(here.unpair("nook").await, None);
    assert_eq!(here.noted().await, [[""; 4]; 0]);
    here.pair("nook", &partner(2)).await;
    here.pair("attic", &partner(3)).await;
    let late = message((1, "web"), (2, "db"));
    here.store.queue(from_ref(&late), SOON).await.unwrap();
    here.at(START + 2000);
    let queued = here.queue(&message((1, "web"), (2, "db"))).await;
    let delivered = here.queue(&message((1, "web"), (2, "api"))).await;
    let read = here.queue(&message((1, "web"), (2, "ci"))).await;
    let elsewhere = here.queue(&message((1, "web"), (3, "db"))).await;
    let local = here.queue(&message((1, "web"), (1, "web"))).await;
    for id in [delivered, read] {
        here.store.accepted(&key(2), id).await.unwrap();
    }
    let receipt = Receipt {
        id: read,
        end: End::Acked,
    };
    here.store.ended(&key(2), receipt).await.unwrap();

    assert_eq!(here.unpair("nook").await, Some([2; 32]));
    assert_eq!(here.paired().await, [("attic".into(), partner(3))]);
    assert_eq!(here.unpair("nook").await, None);
    for (id, state) in [
        (late.message().id, Sent::Expired),
        (queued, Sent::Refused),
        (delivered, Sent::Refused),
        (read, Sent::Acked),
        (elsewhere, Sent::Queued),
        (local, Sent::Queued),
    ] {
        assert_eq!(here.store.sent(id).await.unwrap(), Some(state));
    }
    assert_eq!(here.store.queued(&key(2)).await.unwrap(), []);
    let notices = here.notices().await;
    let told = notices.iter().map(|it| (it.id, it.reason, it.delivered));
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            (late.message().id, None, false),
            (queued, Some(Reason::Unpaired), false),
            (delivered, Some(Reason::Unpaired), true),
        ]
    );
    let fate = here.store.fate(&name("web"), queued).await.unwrap();
    assert_eq!(fate, Some((Sent::Refused, Some(Reason::Unpaired))));
    let tracks = here.store.tracks(&key(1), Some(delivered), 1).await;
    let steps = &tracks.unwrap()[0].steps;
    let last = steps.last().unwrap().1;
    assert_eq!(last, Step::Refused(Some(Reason::Unpaired)));

    let entries = here.store.history().await.unwrap();
    let of = |id: MessageId| {
        let rows = entries.iter().filter(move |row| row.id == id.to_string());
        rows.map(|row| format!("{} {}", row.kind, row.reason))
            .collect::<Vec<_>>()
    };
    assert_eq!(of(queued), ["queued ", "refused unpaired"]);
    assert_eq!(of(delivered), ["queued ", "delivered ", "refused unpaired"]);
    assert_eq!(of(read), ["queued ", "delivered ", "acked "]);
    assert_eq!(of(elsewhere), ["queued "]);
}

/// A late answer changes nothing, also if it was on its way when the pairing ended.
#[tokio::test]
async fn what_unpairing_has_ended_stays_so() {
    let mut here = Here::new().await;
    here.pair("nook", &partner(2)).await;
    let id = here.queue(&message((1, "web"), (2, "db"))).await;
    here.unpair("nook").await;
    here.pair("nook", &partner(2)).await;
    here.store.accepted(&key(2), id).await.unwrap();
    let receipt = Receipt {
        id,
        end: End::Acked,
    };
    here.store.ended(&key(2), receipt).await.unwrap();
    let full = Refusal::MailboxFull;
    here.store.refused(&key(2), id, full).await.unwrap();
    let fate = here.store.fate(&name("web"), id).await.unwrap();
    assert_eq!(fate, Some((Sent::Refused, Some(Reason::Unpaired))));
}

#[tokio::test]
async fn what_has_arrived_can_still_be_read() {
    let mut here = Here::new().await;
    here.pair("nook", &partner(2)).await;
    let message = message((2, "db"), (1, "web"));
    here.handed(&message).await;
    let id = message.message().id;
    here.unpair("nook").await;
    assert_eq!(here.inbox().await, [id]);
    let acked = here.store.ack(&name("web"), &key(2), id).await.unwrap();
    assert_eq!(acked, Acked::Now);
}

/// The other machine may not have ended the pairing, and still wait for answers.
#[tokio::test]
async fn a_message_from_before_the_pairing_ended_is_not_delivered_twice() {
    // After the longer time, what the other machine knows is forgotten.
    for days in [1, 100] {
        let mut here = Here::new().await;
        here.pair("nook", &partner(2)).await;
        let messages = [(); 4].map(|()| message((2, "db"), (1, "web")));
        for message in &messages {
            assert_eq!(here.handed(message).await, Received::Accepted);
        }
        let [read, late, waits, known] = messages.each_ref().map(|it| it.message().id);
        let web = name("web");
        for id in [read, known] {
            here.store.ack(&web, &key(2), id).await.unwrap();
        }
        here.store.confirmed(&key(2), known).await.unwrap();
        here.unpair("nook").await;
        here.store.ack(&web, &key(2), late).await.unwrap();
        here.at(START + days * DAY).sweep().await.unwrap();

        here.pair("nook", &partner(2)).await;
        // It would not send them again after their time.
        if days == 1 {
            for message in &messages {
                assert_eq!(here.handed(message).await, Received::Accepted);
            }
            assert_eq!(here.inbox().await, [waits], "once");
            here.store.ack(&web, &key(2), waits).await.unwrap();
        }
        let end = if days == 1 { End::Acked } else { End::Expired };
        let ended = [(read, End::Acked), (late, End::Acked), (waits, end)];
        let receipts = here.store.receipts(&key(2), 10).await.unwrap();
        assert_eq!(receipts, ended.map(|(id, end)| Receipt { id, end }));
        let tracks = here.store.tracks(&key(1), Some(known), 1).await.unwrap();
        assert_eq!(tracks.is_empty(), days == 100);
    }
}

#[tokio::test]
async fn an_unpaired_machine_does_not_come_back_with_the_same_code() {
    let mut here = Here::new().await;
    here.invite("nook").await;
    here.spend(&SECRET, &partner(2)).await;
    here.unpair("nook").await;
    let back = here.spend(&SECRET, &partner(2)).await;
    assert_eq!(back, Pairing::WrongSecret);
    assert_eq!(here.paired().await, []);

    // An invite that another machine used, or nobody yet, goes on.
    here.pair("attic", &partner(3)).await;
    here.invite("nook").await;
    here.unpair("attic").await;
    assert_eq!(here.spend(&SECRET, &partner(2)).await, DONE);
    here.pair("attic", &partner(3)).await;
    here.unpair("attic").await;
    assert_eq!(here.spend(&SECRET, &partner(2)).await, DONE);
}

/// Everything in the database, as text and as hex.
async fn content(path: &Path) -> String {
    let options = EncryptionOpts {
        cipher: "aes256gcm".into(),
        hexkey: "07".repeat(32),
    };
    let builder = Builder::new_local(path.to_str().unwrap())
        .experimental_encryption(true)
        .with_encryption(options);
    let connection = builder.build().await.unwrap().connect().unwrap();
    let sql = "SELECT name FROM sqlite_schema WHERE type = 'table'";
    let mut rows = connection.query(sql, ()).await.unwrap();
    let mut tables = Vec::new();
    while let Some(row) = rows.next().await.unwrap() {
        tables.push(row.get::<String>(0).unwrap());
    }
    assert!(tables.contains(&"invite".to_owned()), "{tables:?}");
    let mut content = String::new();
    for table in tables {
        let sql = format!("SELECT * FROM {table}");
        let mut rows = connection.query(sql, ()).await.unwrap();
        while let Some(row) = rows.next().await.unwrap() {
            for column in 0..row.column_count() {
                content += &match row.get_value(column).unwrap() {
                    Value::Text(text) => text,
                    Value::Blob(bytes) => {
                        let hex = bytes.iter().map(|byte| format!("{byte:02x}"));
                        hex.collect::<String>() + &String::from_utf8_lossy(&bytes)
                    }
                    other => format!("{other:?}"),
                };
                content.push('\n');
            }
        }
    }
    content
}

#[tokio::test]
async fn the_secret_is_never_stored_or_shown() {
    let mut here = Here::new().await;
    here.invite("nook").await;
    let mut shown = format!("{:?}", here.spend(&[0; 16], &partner(3)).await);
    shown += &format!("{:?}", here.spend(&SECRET, &partner(2)).await);
    shown += &format!("{:?}", here.store.history().await.unwrap());
    shown += &format!("{:?}", here.store.machines().await.unwrap());
    let path = here.path.clone();
    let Here { store, _folder, .. } = here;
    store.close().await.unwrap();
    shown += &content(&path).await;
    assert!(shown.contains("192.0.2.7:4500"), "{shown}");
    let hex: String = SECRET.iter().map(|byte| format!("{byte:02x}")).collect();
    for secret in [
        str::from_utf8(&SECRET).unwrap(),
        &hex,
        &format!("{SECRET:?}"),
    ] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

fn news(change: Change, label: &str, machine: u8, at: u64) -> PairingNews {
    PairingNews {
        change,
        label: label.parse().unwrap(),
        machine: key(machine),
        at: i64::try_from(at).unwrap(),
    }
}

impl Here {
    async fn news(&mut self, of: &str) -> Vec<PairingNews> {
        self.store.pairings(&name(of)).await.unwrap()
    }

    async fn unread_news(&self, of: &str) -> Vec<PairingNews> {
        self.store.unread(&name(of)).await.unwrap().pairings
    }
}

/// Only the store writes these. Nothing that a session sends can become one.
#[tokio::test]
async fn every_mailbox_hears_of_each_pairing_once() {
    let mut here = Here::new().await;
    here.store.enter(Path::new("/db"), None).await.unwrap();
    here.pair("nook", &partner(2)).await;
    let paired = [news(Change::Paired, "nook", 2, START)];
    for _ in 0..2 {
        assert_eq!(here.unread_news("web").await, paired, "until it is listed");
    }
    assert_eq!(here.news("web").await, paired);
    assert_eq!(here.news("web").await, []);
    assert_eq!(here.unread_news("web").await, []);
    assert_eq!(here.news("db").await, paired, "each mailbox for itself");

    here.at(START + 1000);
    here.pair("nook", &partner_with(2, 5)).await;
    // Nothing changes, so there is nothing to hear.
    here.pair("nook", &partner_with(2, 5)).await;
    here.at(START + 2000);
    here.unpair("nook").await;
    let later = [
        news(Change::Again, "nook", 2, START + 1000),
        news(Change::Unpaired, "nook", 2, START + 2000),
    ];
    assert_eq!(here.unread_news("web").await, later);
    assert_eq!(here.news("web").await, later);
    assert_eq!(here.news("web").await, []);
    assert_eq!(here.news("nobody").await, []);
}

#[tokio::test]
async fn a_new_mailbox_hears_only_of_later_pairings() {
    let mut here = Here::new().await;
    here.pair("nook", &partner(2)).await;
    // Many other steps come after that one.
    let id = here.queue(&message((1, "web"), (2, "db"))).await;
    here.store.accepted(&key(2), id).await.unwrap();
    let api = here.store.enter(Path::new("/api"), None).await.unwrap();
    assert_eq!(here.news(api.as_str()).await, []);
    here.at(START + 1000);
    here.pair("attic", &partner(3)).await;
    let renamed = here.store.rename(&api, &name("app")).await.unwrap();
    assert_eq!(renamed, Renamed::Done);
    let attic = [news(Change::Paired, "attic", 3, START + 1000)];
    assert_eq!(here.news("app").await, attic, "it keeps what it heard");
    assert_eq!(here.news("web").await.len(), 2);
}

/// Another device may hold that machine's place on the link now, so the user must see it as new.
#[tokio::test]
async fn a_pairing_with_another_link_key_or_label_starts_anew() {
    let mut here = Here::new().await;
    here.pair("nook", &partner(2)).await;
    here.at(START + DAY);
    here.pair("nook", &partner_with(2, 5)).await;
    let paired = here.store.machines().await.unwrap();
    assert_eq!(paired[0].since, i64::try_from(START + DAY).unwrap());
    here.at(START + 2 * DAY);
    here.pair("nano", &partner_with(2, 5)).await;
    let paired = here.store.machines().await.unwrap();
    assert_eq!(paired[0].since, i64::try_from(START + 2 * DAY).unwrap());
    // Only the address: the same device, somewhere else.
    here.at(START + 3 * DAY);
    let moved = Partner {
        address: "[2001:db8::7]:4600".parse().unwrap(),
        ..partner_with(2, 5)
    };
    here.pair("nano", &moved).await;
    let paired = here.store.machines().await.unwrap();
    assert_eq!(paired[0].since, i64::try_from(START + 2 * DAY).unwrap());
}
