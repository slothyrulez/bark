//! What a session of this machine asks for, together with the delivery on this machine.

use std::path::{Path, PathBuf};
use std::slice::from_ref;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use bark_proto::{
    Draft, End, MachineKey, MessageId, Refusal, SessionName, SigningKey, Text, Verified,
};
use bark_store::{
    Acked, Here, Limits, Part, Reason, Receipt, Received, Sent, Step, Store, StoreError, StoreKey,
};
use tempfile::TempDir;
use turso::{Builder, EncryptionOpts};

const HOUR: Duration = Duration::from_secs(60 * 60);

fn key(number: u8) -> SigningKey {
    SigningKey::from_bytes(&[number; 32])
}

fn own() -> MachineKey {
    key(1).machine_key()
}

/// A mailbox holds two messages.
fn here() -> Here {
    Here {
        machine: own(),
        limits: Limits {
            message_bytes: 100,
            mailbox_messages: 2,
        },
        hops_max: 1,
    }
}

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn draft(from: &str, to: &str) -> Draft {
    Draft {
        id: MessageId::random(),
        from: name(from),
        from_id: None,
        to: name(to),
        to_machine: own(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hello"),
    }
}

fn message(from: &str, to: &str) -> Verified {
    key(1).sign(draft(from, to))
}

fn id(message: &Verified) -> MessageId {
    message.message().id
}

/// The store of a machine with the sessions `api`, `web` and `ops`.
struct Machine {
    folder: TempDir,
    store: Store,
    time: Arc<Mutex<SystemTime>>,
}

impl Machine {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let time = Arc::new(Mutex::new(SystemTime::now()));
        let mut store = open(&path(&folder), &time).await;
        for session in ["/api", "/web", "/ops"] {
            store.enter(Path::new(session), None).await.unwrap();
        }
        Self {
            folder,
            store,
            time,
        }
    }

    /// Changes the database while no store has it.
    async fn damage(self, sql: String) -> Self {
        let Self {
            folder,
            store,
            time,
        } = self;
        store.close().await.unwrap();
        let options = EncryptionOpts {
            cipher: "aes256gcm".into(),
            hexkey: "07".repeat(32),
        };
        let builder = Builder::new_local(path(&folder).to_str().unwrap())
            .experimental_encryption(true)
            .with_encryption(options);
        let database = builder.build().await.unwrap();
        let connection = database.connect().unwrap();
        assert_eq!(connection.execute(sql, ()).await.unwrap(), 1);
        drop((connection, database));
        let store = open(&path(&folder), &time).await;
        Self {
            folder,
            store,
            time,
        }
    }

    async fn sends(&mut self, messages: &[Verified]) {
        let sent = self.store.send(&here(), None, messages, HOUR).await;
        sent.unwrap().delivered.unwrap();
    }

    async fn ends(&mut self, by: &str, ids: &[MessageId]) -> Vec<Acked> {
        let ended = self.store.done_with(&here(), &name(by), ids).await.unwrap();
        ended.delivered.unwrap();
        ended.done
    }

    async fn is(&self, message: &Verified) -> Sent {
        self.store.sent(id(message)).await.unwrap().unwrap()
    }

    async fn lists(&mut self, mailbox: &str) -> Vec<MessageId> {
        let page = self.store.mailbox(&name(mailbox), Part::ALL).await.unwrap();
        page.messages.iter().map(|it| it.message.id).collect()
    }
}

fn path(folder: &TempDir) -> PathBuf {
    folder.path().join("bark.db")
}

async fn open(path: &Path, time: &Arc<Mutex<SystemTime>>) -> Store {
    let store = Store::open(path, &StoreKey::from_bytes(&[7; 32])).await;
    let time = Arc::clone(time);
    store.unwrap().with_clock(move || *time.lock().unwrap())
}

/// One is delivered, one waits for room, one ends, and one waits for its machine.
#[tokio::test]
async fn each_message_of_one_send_goes_its_own_way() {
    let mut machine = Machine::new().await;
    let fill = [message("ops", "web"), message("ops", "web")];
    machine.sends(&fill).await;
    let (free, full) = (message("api", "ops"), message("api", "web"));
    let nobody = message("api", "nobody");
    let mut away = draft("api", "web");
    away.to_machine = key(2).machine_key();
    let away = key(1).sign(away);
    let all = [&free, &full, &nobody, &away].map(Clone::clone);
    machine.sends(&all).await;

    let store = &mut machine.store;
    let mut fates = Vec::new();
    for message in &all {
        fates.push(
            store
                .fate(&name("api"), id(message))
                .await
                .unwrap()
                .unwrap(),
        );
    }
    let refused = |why: Refusal| Some(Reason::from(why));
    let expected = [
        (Sent::Delivered, None),
        (Sent::Queued, refused(Refusal::MailboxFull)),
        (Sent::Refused, refused(Refusal::UnknownRecipient)),
        (Sent::Queued, None),
    ];
    assert_eq!(fates, expected);
    assert_eq!(machine.lists("ops").await, [id(&free)]);

    // The one that waited gets the room, in the same request that makes it.
    let listed = machine.lists("web").await;
    assert_eq!(listed, fill.each_ref().map(id));
    assert_eq!(machine.ends("web", &listed[..1]).await, [Acked::Now]);
    assert_eq!(machine.is(&fill[0]).await, Sent::Acked);
    assert_eq!(machine.is(&full).await, Sent::Delivered);
    assert_eq!(machine.lists("web").await, [id(&fill[1]), id(&full)]);
    assert_eq!(machine.store.check(&own()).await.unwrap().broken, None);
}

/// Its steps in the history are those of any other message, in that order.
#[tokio::test]
async fn a_message_leaves_the_same_steps_as_before() {
    let mut machine = Machine::new().await;
    let sent = message("api", "web");
    machine.sends(from_ref(&sent)).await;
    machine.lists("web").await;
    machine.ends("web", &[id(&sent)]).await;
    let history = machine.store.history().await.unwrap();
    let kinds: Vec<_> = history.iter().map(|it| it.kind.as_str()).collect();
    assert_eq!(kinds, ["queued", "delivered", "listed", "acked"]);
    let tracks = machine.store.tracks(&own(), Some(id(&sent)), 1).await;
    let steps = &tracks.unwrap()[0].steps;
    assert!(matches!(steps.last().unwrap().1, Step::Acked), "{steps:?}");
}

/// Nobody can have a message ended that the session has not seen, and what ended before is said to have.
#[tokio::test]
async fn each_id_has_its_own_answer() {
    let mut machine = Machine::new().await;
    let sent = [message("api", "web"), message("ops", "web")];
    machine.sends(&sent).await;
    let ids = [id(&sent[0]), MessageId::random(), id(&sent[1])];
    assert_eq!(machine.ends("web", &ids).await, [Acked::Unknown; 3]);
    machine.lists("web").await;
    assert_eq!(machine.ends("web", &ids[..1]).await, [Acked::Now]);
    let all = machine.ends("web", &ids).await;
    assert_eq!(all, [Acked::Before, Acked::Unknown, Acked::Now]);
}

/// The same bounds as for a message from another machine.
#[tokio::test]
async fn it_takes_no_message_that_it_would_refuse_from_another_machine() {
    let mut machine = Machine::new().await;
    let mut long = draft("api", "web");
    long.text = Text::from("x".repeat(101));
    let forwards = |hops| {
        let mut message = key(1).sign(draft("api", "api"));
        for _ in 0..hops {
            message = key(1).forward(draft("api", "api"), message.message().clone());
        }
        key(1).forward(draft("api", "web"), message.message().clone())
    };
    // By another key: only its machine may send it from here.
    let other = key(2).sign(draft("api", "web"));
    let cases = [
        (key(1).sign(long), Refusal::TooLarge),
        (forwards(1), Refusal::TooDeep),
        (other, Refusal::BadSignature),
    ];
    for (message, why) in cases {
        machine.sends(from_ref(&message)).await;
        let fate = machine.store.fate(&name("api"), id(&message)).await;
        assert_eq!(fate.unwrap(), Some((Sent::Refused, Some(why.into()))));
    }
    machine.sends(&[forwards(0)]).await;
    assert_eq!(machine.lists("web").await.len(), 1);
}

/// A message that ran out of time ends before the new one looks for room, and its sender on another machine waits to
/// hear it.
#[tokio::test]
async fn a_send_finds_the_room_of_what_ran_out_of_time() {
    let mut machine = Machine::new().await;
    let there = key(2);
    let old = there.sign(draft("far", "web"));
    let (by, limits) = (there.machine_key(), here().limits);
    let store = &mut machine.store;
    let received = store.receive(&own(), &by, &old, HOUR, &limits).await;
    assert_eq!(received.unwrap(), Received::Accepted);
    machine.sends(&[message("ops", "web")]).await;
    assert!(!machine.store.ended_by_time());
    *machine.time.lock().unwrap() += HOUR;
    let new = message("api", "web");
    machine.sends(from_ref(&new)).await;
    assert_eq!(machine.is(&new).await, Sent::Delivered);
    assert!(machine.store.ended_by_time());
    let receipt = Receipt {
        id: id(&old),
        end: End::Expired,
    };
    let receipts = machine.store.receipts(&there.machine_key(), 10).await;
    assert_eq!(receipts.unwrap(), [receipt]);
}

/// A message that cannot be read any more blocks the delivery. What a session asks for later is saved all the same, and
/// delivered once the delivery works again.
#[tokio::test]
async fn what_a_session_asks_for_does_not_fail_with_the_delivery() {
    let mut machine = Machine::new().await;
    let listed = message("ops", "api");
    machine.sends(from_ref(&listed)).await;
    machine.lists("api").await;
    let bad = message("api", "web");
    machine.store.queue(from_ref(&bad), HOUR).await.unwrap();
    let sql = |set: &str| format!("UPDATE outbox SET {set} WHERE id = '{}'", id(&bad));
    let mut machine = machine.damage(sql("message = 'x' || message")).await;

    let new = message("ops", "web");
    let sent = machine
        .store
        .send(&here(), None, from_ref(&new), HOUR)
        .await;
    assert!(sent.unwrap().delivered.is_err());
    assert_eq!(machine.is(&new).await, Sent::Queued);
    let ids = [id(&listed)];
    let ended = machine.store.done_with(&here(), &name("api"), &ids).await;
    let ended = ended.unwrap();
    assert_eq!(ended.done, [Acked::Now]);
    assert!(ended.delivered.is_err());
    assert_eq!(machine.lists("api").await, []);
    assert_eq!(machine.is(&listed).await, Sent::Delivered, "not told yet");
    assert!(machine.store.deliver(&here()).await.is_err());

    let mut machine = machine.damage(sql("message = substr(message, 2)")).await;
    machine.store.deliver(&here()).await.unwrap();
    assert_eq!(machine.lists("web").await, [id(&bad), id(&new)]);
    assert_eq!(machine.is(&listed).await, Sent::Acked);
    assert_eq!(machine.store.check(&own()).await.unwrap().broken, None);
}

/// Of a send that fails, nothing is kept: neither its other messages, nor the end of the message that it answers.
#[tokio::test]
async fn a_send_that_fails_leaves_nothing() {
    let mut machine = Machine::new().await;
    let asked = message("web", "api");
    machine.sends(from_ref(&asked)).await;
    machine.lists("api").await;
    let mut answer = draft("api", "web");
    answer.in_reply_to = Some(id(&asked));
    let answer = key(1).sign(answer);
    let used = [answer.clone(), asked.clone()];
    let failed = machine.store.send(&here(), None, &used, HOUR).await;
    assert!(matches!(failed, Err(StoreError::IdUsed)), "{failed:?}");
    assert_eq!(machine.store.sent(id(&answer)).await.unwrap(), None);
    assert_eq!(machine.is(&asked).await, Sent::Delivered);

    let sent = machine
        .store
        .send(&here(), None, from_ref(&answer), HOUR)
        .await;
    assert_eq!(sent.unwrap().done, Some(Acked::Now));
    assert_eq!(
        machine.is(&asked).await,
        Sent::Acked,
        "its sender knows at once"
    );
}

/// The copies of a broadcast are found by its id.
#[tokio::test]
async fn a_broadcast_is_delivered_in_one_step_too() {
    let mut machine = Machine::new().await;
    let copies = [message("api", "web"), message("api", "ops")];
    let all = MessageId::random();
    let sent = machine.store.send(&here(), Some(all), &copies, HOUR).await;
    sent.unwrap().delivered.unwrap();
    let found = machine.store.copies(&name("api"), all).await.unwrap();
    let found: Vec<_> = found.into_iter().map(|(.., id)| id).collect();
    assert_eq!(found, copies.each_ref().map(id));
    for (mailbox, copy) in ["web", "ops"].iter().zip(&copies) {
        assert_eq!(machine.lists(mailbox).await, [id(copy)]);
    }
}

/// The next message of a queue waits for the answer to the one before it. That it was refused is an answer too.
#[tokio::test]
async fn a_refused_message_holds_up_none_behind_it() {
    let mut machine = Machine::new().await;
    let mut long = draft("api", "web");
    long.text = Text::from("x".repeat(101));
    let both = [key(1).sign(long), message("api", "web")];
    machine.sends(&both).await;
    assert_eq!(machine.is(&both[0]).await, Sent::Refused);
    assert_eq!(machine.is(&both[1]).await, Sent::Delivered);
}

/// Whichever request finds that a message ran out of time, its sender on another machine can hear it at once.
#[tokio::test]
async fn each_request_says_that_a_message_ran_out_of_time() {
    let requests = ["send", "done with", "deliver"];
    let mut say = Vec::new();
    for request in requests {
        let mut machine = Machine::new().await;
        let there = key(2);
        let old = there.sign(draft("far", "web"));
        let (by, limits) = (there.machine_key(), here().limits);
        let store = &mut machine.store;
        let received = store.receive(&own(), &by, &old, HOUR, &limits).await;
        assert_eq!(received.unwrap(), Received::Accepted);
        *machine.time.lock().unwrap() += HOUR;
        assert!(!store.ended_by_time());
        let delivered = match request {
            "send" => {
                let new = message("api", "ops");
                let sent = store.send(&here(), None, from_ref(&new), HOUR).await;
                sent.unwrap().delivered
            }
            "done with" => {
                let ended = store.done_with(&here(), &name("api"), &[]).await;
                ended.unwrap().delivered
            }
            _ => store.deliver(&here()).await,
        };
        delivered.unwrap();
        if store.ended_by_time() {
            say.push(request);
        }
    }
    assert_eq!(say, requests);
}

/// The session has seen both, and has one id for them.
#[tokio::test]
async fn an_id_of_two_machines_ends_both_messages() {
    let mut machine = Machine::new().await;
    let limits = Limits {
        mailbox_messages: 4,
        ..here().limits
    };
    let same = MessageId::random();
    let machines = [key(2), key(3)];
    for there in &machines {
        let mut draft = draft("far", "web");
        draft.id = same;
        let (by, message) = (there.machine_key(), there.sign(draft));
        let store = &mut machine.store;
        let received = store.receive(&own(), &by, &message, HOUR, &limits).await;
        assert_eq!(received.unwrap(), Received::Accepted);
    }
    assert_eq!(machine.lists("web").await, [same, same]);
    assert_eq!(machine.ends("web", &[same]).await, [Acked::Now]);
    assert_eq!(machine.lists("web").await, []);
    for there in &machines {
        let receipts = machine.store.receipts(&there.machine_key(), 10).await;
        let end = End::Acked;
        assert_eq!(receipts.unwrap(), [Receipt { id: same, end }]);
    }
}
