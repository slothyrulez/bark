//! What `bark status` and `bark log` get to see.

mod common;

use common::Handed;
use std::path::Path;
use std::slice::from_ref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use bark_proto::{
    Broadcast, Draft, EXPIRY_MAX, End, MachineKey, MessageId, Refusal, SessionName, Share,
    SigningKey, Text, Verified,
};
use bark_store::{
    Limits, Load, Part, Queue, Receipt, Received, Step, Store, StoreKey, Track, Unended,
};
use tempfile::TempDir;

const LIMITS: Limits = Limits {
    message_bytes: 100,
    // Messages from another machine fill at most 2.
    mailbox_messages: 4,
};
const SOON: Duration = Duration::from_millis(1000);

fn name(name: &str) -> SessionName {
    name.parse().unwrap()
}

fn key(machine: u8) -> MachineKey {
    SigningKey::from_bytes(&[machine; 32]).machine_key()
}

fn message(from: (u8, &str), to: (u8, &str)) -> Verified {
    answer(from, to, None)
}

fn answer(from: (u8, &str), to: (u8, &str), in_reply_to: Option<MessageId>) -> Verified {
    draft(from, to, in_reply_to, None)
}

/// One of the messages that went to every session at once.
fn copy(from: (u8, &str), to: (u8, &str)) -> Verified {
    draft(from, to, None, Some(Broadcast::Quiet))
}

fn draft(
    from: (u8, &str),
    to: (u8, &str),
    in_reply_to: Option<MessageId>,
    broadcast: Option<Broadcast>,
) -> Verified {
    SigningKey::from_bytes(&[from.0; 32]).sign(Draft {
        id: MessageId::random(),
        from: name(from.1),
        from_id: None,
        to: name(to.1),
        to_machine: key(to.0),
        in_reply_to,
        depth: 0,
        broadcast,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("hélo"),
    })
}

/// What `web`, the first mailbox, has in a queue.
fn of_web(messages: usize) -> Share {
    Share {
        mailbox: Some(1),
        name: name("web"),
        messages,
    }
}

fn load(mailbox: &str, unread: usize, waiting: usize) -> Load {
    Load {
        name: name(mailbox),
        unread,
        waiting,
        mailbox: Some(if mailbox == "web" { 1 } else { 2 }),
        conversation: None,
        agent: None,
    }
}

/// On machine 1, with a clock that stands still, in milliseconds.
struct Here {
    store: Store,
    clock: Arc<AtomicU64>,
    _folder: TempDir,
}

impl Here {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("bark.db");
        let store = Store::open(&path, &StoreKey::from_bytes(&[7; 32])).await;
        let clock = Arc::new(AtomicU64::new(10));
        let reads = Arc::clone(&clock);
        let mut store = store.unwrap().with_clock(move || {
            SystemTime::UNIX_EPOCH + Duration::from_millis(reads.load(Ordering::Relaxed))
        });
        for folder in ["/web", "/api"] {
            store.enter(Path::new(folder), None).await.unwrap();
        }
        Self {
            store,
            clock,
            _folder: folder,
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

    async fn track(&self, id: MessageId) -> Track {
        let mut tracks = self.store.tracks(&key(1), Some(id), 10).await.unwrap();
        assert_eq!(tracks.len(), 1, "{tracks:?}");
        tracks.remove(0)
    }

    async fn ids(&self, at_most: usize) -> Vec<MessageId> {
        let tracks = self.store.tracks(&key(1), None, at_most).await.unwrap();
        tracks.into_iter().map(|track| track.id).collect()
    }
}

#[tokio::test]
async fn a_message_between_two_sessions_here_is_one_track() {
    let mut here = Here::new().await;
    let message = message((1, "web"), (1, "api"));
    let id = here.queue(100, &message, EXPIRY_MAX).await;
    let full = Refusal::MailboxFull;
    here.at(200).refused(&key(1), id, full).await.unwrap();
    here.at(300).refused(&key(1), id, full).await.unwrap();
    here.handed(400, &message, EXPIRY_MAX).await;
    here.at(410).accepted(&key(1), id).await.unwrap();
    here.at(500).mailbox(&name("api"), Part::ALL).await.unwrap();
    here.at(550).mailbox(&name("api"), Part::ALL).await.unwrap();
    here.at(600).ack(&name("api"), &key(1), id).await.unwrap();
    let end = End::Acked;
    let receipt = Receipt { id, end };
    here.at(610).ended(&key(1), receipt).await.unwrap();
    let expected = Track {
        id,
        from: name("web"),
        from_machine: key(1),
        to: name("api"),
        to_machine: key(1),
        bytes: 5,
        steps: vec![
            (100, Step::Queued),
            (300, Step::HeldBack(full)),
            (410, Step::Delivered),
            (500, Step::Listed),
            (600, Step::Acked),
        ],
        behind: None,
        from_mailbox: Some(1),
        to_mailbox: Some(2),
        in_reply_to: None,
        broadcast: None,
    };
    assert_eq!(here.track(id).await, expected);
}

/// The clock may tell the same time for many of them.
#[tokio::test]
async fn messages_of_one_moment_are_in_their_order_too() {
    let mut here = Here::new().await;
    let mut arrived = Vec::new();
    let mut queued = Vec::new();
    for _ in 0..2 {
        let (from, to) = (
            message((2, "db"), (1, "api")),
            message((1, "web"), (2, "db")),
        );
        arrived.push(here.handed(100, &from, EXPIRY_MAX).await);
        queued.push(here.queue(200, &to, EXPIRY_MAX).await);
    }
    assert_eq!(here.ids(4).await, [&arrived[..], &queued].concat());
    assert_eq!(here.ids(3).await, [&arrived[1..], &queued].concat());
}

#[tokio::test]
async fn the_track_of_a_message_from_another_machine_starts_here() {
    let mut here = Here::new().await;
    let message = message((2, "db"), (1, "api"));
    let id = here.handed(100, &message, SOON).await;
    here.at(5000).sweep().await.unwrap();
    let track = here.track(id).await;
    assert_eq!((track.from_machine, track.bytes), (key(2), 5));
    assert_eq!(track.steps, [(100, Step::Arrived), (1100, Step::Expired)]);
}

#[tokio::test]
async fn the_track_of_a_message_to_another_machine_ends_with_what_that_said() {
    let mut here = Here::new().await;
    let message = || message((1, "web"), (2, "db"));
    let id = here.queue(100, &message(), EXPIRY_MAX).await;
    let unknown = Refusal::UnknownRecipient;
    here.at(200).refused(&key(2), id, unknown).await.unwrap();
    let steps = here.track(id).await.steps;
    assert_eq!(
        steps,
        [
            (100, Step::Queued),
            (200, Step::Refused(Some(unknown.into())))
        ]
    );

    let id = here.queue(300, &message(), EXPIRY_MAX).await;
    here.at(400).accepted(&key(2), id).await.unwrap();
    let end = End::Acked;
    let receipt = Receipt { id, end };
    here.at(500).ended(&key(2), receipt).await.unwrap();
    let steps = here.track(id).await.steps;
    let expected = [
        (300, Step::Queued),
        (400, Step::Delivered),
        (500, Step::Acked),
    ];
    assert_eq!(steps, expected);

    let id = here.queue(600, &message(), SOON).await;
    here.at(5000).sweep().await.unwrap();
    let steps = here.track(id).await.steps;
    assert_eq!(steps, [(600, Step::Queued), (1600, Step::Expired)]);
}

/// Ids are unique only per machine, and a machine can choose them.
#[tokio::test]
async fn another_machine_cannot_change_a_track_with_a_message_of_the_same_id() {
    let mut here = Here::new().await;
    let ours = message((1, "web"), (2, "db"));
    let id = here.queue(100, &ours, EXPIRY_MAX).await;
    let theirs = Draft {
        id,
        from: name("db"),
        from_id: None,
        to: name("api"),
        to_machine: key(1),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 0,
        content_type: None,
        text: Text::from("ok"),
    };
    let theirs = SigningKey::from_bytes(&[2; 32]).sign(theirs);
    here.handed(200, &theirs, EXPIRY_MAX).await;
    here.at(300).mailbox(&name("api"), Part::ALL).await.unwrap();
    here.at(400).ack(&name("api"), &key(2), id).await.unwrap();
    let tracks = here.store.tracks(&key(1), Some(id), 10).await.unwrap();
    assert_eq!(tracks[0].steps, [(100, Step::Queued)]);
    let expected = [
        (200, Step::Arrived),
        (300, Step::Listed),
        (400, Step::Acked),
    ];
    assert_eq!(tracks[1].steps, expected);
}

#[tokio::test]
async fn the_newest_tracks_are_kept_and_the_oldest_of_them_comes_first() {
    let mut here = Here::new().await;
    let first = message((1, "web"), (2, "db"));
    let second = message((2, "db"), (1, "api"));
    let third = message((1, "web"), (2, "db"));
    let ids = [
        here.queue(100, &first, EXPIRY_MAX).await,
        here.handed(200, &second, EXPIRY_MAX).await,
        here.queue(300, &third, EXPIRY_MAX).await,
    ];
    assert_eq!(here.ids(10).await, ids);
    assert_eq!(here.ids(2).await, ids[1..]);
    assert_eq!(here.ids(1).await, ids[2..]);
    let unknown = Some(MessageId::random());
    let tracks = here.store.tracks(&key(1), unknown, 10).await.unwrap();
    assert_eq!(tracks, []);
}

#[tokio::test]
async fn what_waits_is_counted_and_that_changes_nothing() {
    let mut here = Here::new().await;
    let from_db = || message((2, "db"), (1, "api"));
    here.handed(100, &from_db(), EXPIRY_MAX).await;
    here.at(100).mailbox(&name("api"), Part::ALL).await.unwrap();
    here.handed(100, &from_db(), SOON).await;
    let (one, other) = (
        message((1, "web"), (2, "db")),
        message((1, "api"), (2, "db")),
    );
    let id = here.queue(200, &one, EXPIRY_MAX).await;
    here.queue(300, &other, SOON).await;
    let full = Refusal::MailboxFull;
    here.at(400).refused(&key(2), id, full).await.unwrap();

    let expected = Unended {
        mailboxes: vec![load("api", 1, 2), load("web", 0, 0)],
        queues: vec![Queue {
            to: name("db"),
            to_machine: key(2),
            messages: 2,
            since: 200,
            held_back: Some(full),
            senders: vec![
                of_web(1),
                Share {
                    mailbox: Some(2),
                    name: name("api"),
                    messages: 1,
                },
            ],
        }],
    };
    for _ in 0..2 {
        assert_eq!(here.store.unended(&key(1)).await.unwrap(), expected);
        here.store.tracks(&key(1), None, 10).await.unwrap();
    }
    assert_eq!(here.store.announce(&name("api")).await.unwrap().len(), 1);

    // Nobody has swept yet, and what ran out counts no more.
    let left = here.at(2000).unended(&key(1)).await.unwrap();
    assert_eq!(left.mailboxes[0], load("api", 0, 1));
    assert_eq!(left.queues[0].messages, 1);
}

/// The node looks for them only now and then.
#[tokio::test]
async fn what_ran_out_has_expired_before_anybody_noted_it() {
    let mut here = Here::new().await;
    let queued = here.queue(100, &message((1, "web"), (2, "db")), SOON).await;
    let arrived = here
        .handed(100, &message((2, "db"), (1, "api")), SOON)
        .await;
    let delivered = here.queue(100, &message((1, "web"), (2, "db")), SOON).await;
    here.at(200).accepted(&key(2), delivered).await.unwrap();
    for (now, steps) in [(1099, 1), (1100, 2)] {
        here.at(now);
        for id in [queued, arrived] {
            assert_eq!(here.track(id).await.steps.len(), steps);
        }
    }
    let expired = (1100, Step::Expired);
    assert_eq!(here.track(queued).await.steps[1], expired);
    assert_eq!(here.track(arrived).await.steps[1], expired);
    // Only the other machine knows whether it was read.
    assert_eq!(
        here.track(delivered).await.steps,
        [(100, Step::Queued), (200, Step::Delivered)]
    );
}

#[tokio::test]
async fn a_message_behind_one_that_is_held_back_says_so() {
    let mut here = Here::new().await;
    let first = here
        .queue(100, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    let second = here
        .queue(100, &message((1, "web"), (2, "db")), EXPIRY_MAX)
        .await;
    let others = [
        here.queue(100, &message((1, "api"), (2, "db")), EXPIRY_MAX)
            .await,
        here.queue(100, &message((1, "web"), (2, "log")), EXPIRY_MAX)
            .await,
        here.queue(100, &message((1, "web"), (3, "db")), EXPIRY_MAX)
            .await,
    ];
    assert_eq!(here.track(second).await.behind, None);
    let full = Refusal::MailboxFull;
    here.at(200).refused(&key(2), first, full).await.unwrap();
    assert_eq!(here.track(second).await.behind, Some(full));
    assert_eq!(here.track(first).await.behind, None, "it says it itself");
    for id in others {
        assert_eq!(here.track(id).await.behind, None, "another queue");
    }
    here.at(300).accepted(&key(2), first).await.unwrap();
    assert_eq!(here.track(second).await.behind, None);
}

#[tokio::test]
async fn what_waits_for_an_old_name_is_counted_for_the_mailbox() {
    let mut here = Here::new().await;
    here.queue(100, &message((1, "web"), (1, "api")), EXPIRY_MAX)
        .await;
    here.queue(100, &message((1, "web"), (2, "api")), EXPIRY_MAX)
        .await;
    let (api, site) = (name("api"), name("site"));
    here.at(200).rename(&api, &site).await.unwrap();
    here.queue(300, &message((1, "web"), (1, "site")), EXPIRY_MAX)
        .await;
    let full = Refusal::MailboxFull;
    let last = here
        .queue(300, &message((1, "web"), (1, "site")), EXPIRY_MAX)
        .await;
    here.at(400).refused(&key(1), last, full).await.unwrap();
    let queue = |to: &SessionName, machine, messages, held_back| Queue {
        to: to.clone(),
        to_machine: key(machine),
        messages,
        since: 100,
        held_back,
        senders: vec![of_web(messages)],
    };
    let queues = here.store.unended(&key(1)).await.unwrap().queues;
    assert_eq!(queues.len(), 2, "{queues:?}");
    assert!(
        queues.contains(&queue(&site, 1, 3, Some(full))),
        "{queues:?}"
    );
    assert!(queues.contains(&queue(&api, 2, 1, None)), "{queues:?}");
}

/// It was ahead, and was set right.
#[tokio::test]
async fn no_step_is_later_than_now() {
    let mut here = Here::new().await;
    let sent = message((1, "web"), (1, "api"));
    let id = here.queue(9000, &sent, EXPIRY_MAX).await;
    let full = Refusal::MailboxFull;
    here.at(9001).refused(&key(1), id, full).await.unwrap();
    here.handed(9002, &sent, EXPIRY_MAX).await;
    here.at(9003).accepted(&key(1), id).await.unwrap();
    here.at(9004)
        .mailbox(&name("api"), Part::ALL)
        .await
        .unwrap();
    let theirs = here
        .handed(9005, &message((2, "db"), (1, "web")), EXPIRY_MAX)
        .await;
    here.at(50).sweep().await.unwrap();
    let steps = here.track(id).await.steps;
    let times: Vec<_> = steps.iter().map(|(time, _)| *time).collect();
    assert_eq!(times, [50; 4], "{steps:?}");
    assert_eq!(here.track(theirs).await.steps, [(50, Step::Arrived)]);
}

/// Its text, which says so too, is deleted when it ends.
#[tokio::test]
async fn what_a_message_answers_is_known_after_it_ended() {
    let mut here = Here::new().await;
    let question = MessageId::random();
    let own = answer((1, "web"), (1, "api"), Some(question));
    let theirs = answer((2, "web"), (1, "api"), Some(question));
    here.queue(100, &own, EXPIRY_MAX).await;
    here.handed(100, &own, EXPIRY_MAX).await;
    let (machine, api) = (key(2), name("api"));
    let received = here
        .at(100)
        .receive(&key(1), &machine, &theirs, EXPIRY_MAX, &LIMITS)
        .await;
    assert_eq!(received.unwrap(), Received::Accepted);
    for (machine, sent) in [(key(1), own), (machine, theirs)] {
        let id = sent.message().id;
        here.at(200).ack(&api, &machine, id).await.unwrap();
        let track = here.track(id).await;
        assert_eq!(track.steps.last(), Some(&(200, Step::Acked)));
        assert_eq!(track.in_reply_to, Some(question));
        assert_eq!(track.to_mailbox, Some(2));
        let from = if machine == key(1) { Some(1) } else { None };
        assert_eq!(track.from_mailbox, from);
    }
}

/// One that waits because the mailbox is full, for example.
#[tokio::test]
async fn d22_an_answer_on_its_way_names_the_mailbox_that_asked() {
    const WEEK: u64 = 7 * 24 * 60 * 60 * 1000;
    let mut here = Here::new().await;
    let question = message((1, "web"), (1, "api"));
    let asked = here.queue(100, &question, EXPIRY_MAX).await;
    let front = name("front");
    here.at(200).rename(&name("web"), &front).await.unwrap();
    let answer = answer((1, "api"), (1, "web"), Some(asked));
    let waits = here.queue(200 + WEEK, &answer, EXPIRY_MAX).await;
    assert_eq!(here.track(waits).await.to_mailbox, Some(1));
}

#[tokio::test]
async fn a_message_on_its_way_names_the_mailbox_that_it_would_get_to() {
    let mut here = Here::new().await;
    let waits = here
        .queue(100, &message((1, "web"), (1, "api")), EXPIRY_MAX)
        .await;
    let ends = here
        .queue(100, &message((1, "web"), (1, "api")), SOON)
        .await;
    let away = here
        .queue(100, &message((1, "web"), (2, "api")), EXPIRY_MAX)
        .await;
    let nobody = here
        .queue(100, &message((1, "web"), (1, "db")), EXPIRY_MAX)
        .await;
    let site = name("site");
    here.at(200).rename(&name("api"), &site).await.unwrap();
    assert_eq!(here.track(waits).await.to_mailbox, Some(2));
    assert_eq!(here.track(away).await.to_mailbox, None);
    assert_eq!(here.track(nobody).await.to_mailbox, None);
    here.at(5000);
    let ended = here.track(ends).await;
    assert_eq!(ended.steps.last(), Some(&(1100, Step::Expired)));
    assert_eq!(ended.to_mailbox, None);
    let refused = Refusal::UnknownRecipient;
    here.at(5000)
        .refused(&key(1), waits, refused)
        .await
        .unwrap();
    assert_eq!(here.track(waits).await.to_mailbox, None);
}

#[tokio::test]
async fn a_mailbox_says_which_conversation_it_had_after_its_session_left() {
    let mut here = Here::new().await;
    let (web, api) = (name("web"), name("api"));
    let went = here.at(100).goes_on(&web, "one", &[], "ended", true).await;
    assert_eq!(went.unwrap(), None);
    here.at(100).leave(&web).await.unwrap();
    let mailboxes = here.store.unended(&key(1)).await.unwrap().mailboxes;
    let had = mailboxes.into_iter().map(|it| (it.name, it.conversation));
    assert_eq!(
        had.collect::<Vec<_>>(),
        [(api, None), (web, Some("one".into()))]
    );
}

/// By its mailbox, because its name may have changed since it sent them. The one with the oldest message is first.
#[tokio::test]
async fn a_queue_says_whose_messages_wait_in_it() {
    let mut here = Here::new().await;
    for (at, from) in [(100, "api"), (200, "web"), (300, "web"), (400, "ghost")] {
        here.queue(at, &message((1, from), (2, "db")), EXPIRY_MAX)
            .await;
    }
    here.queue(500, &message((1, "web"), (1, "api")), EXPIRY_MAX)
        .await;
    here.at(600)
        .rename(&name("web"), &name("site"))
        .await
        .unwrap();
    here.queue(700, &message((1, "site"), (2, "db")), EXPIRY_MAX)
        .await;
    // The mailbox that the second queue is for gets another name too, and then a message from somebody else.
    here.at(800)
        .rename(&name("api"), &name("hub"))
        .await
        .unwrap();
    here.queue(900, &message((1, "ghost"), (1, "hub")), EXPIRY_MAX)
        .await;
    let share = |mailbox, from: &str, messages| Share {
        mailbox,
        name: name(from),
        messages,
    };
    let queues = here.store.unended(&key(1)).await.unwrap().queues;
    assert_eq!(queues.len(), 2, "{queues:?}");
    assert_eq!((&queues[0].to, queues[0].messages), (&name("db"), 5));
    // Nobody ever was `ghost` here, so all that is known of it is the name that the message has.
    let expected = [
        share(Some(2), "hub", 1),
        share(Some(1), "site", 3),
        share(None, "ghost", 1),
    ];
    assert_eq!(queues[0].senders, expected);
    assert_eq!((&queues[1].to, queues[1].messages), (&name("hub"), 2));
    let expected = [share(Some(1), "site", 1), share(None, "ghost", 1)];
    assert_eq!(queues[1].senders, expected);
}

/// Then only the names in the messages tell them apart.
#[tokio::test]
async fn senders_whose_mailbox_is_gone_stay_apart_in_a_queue() {
    let mut here = Here::new().await;
    let (api, hub, web) = (name("api"), name("hub"), name("web"));
    here.at(100).leave(&web).await.unwrap();
    for (at, from, to) in [
        (200, "web", (2, "db")),
        (300, "ghost", (2, "db")),
        (400, "web", (1, "api")),
    ] {
        here.queue(at, &message((1, from), to), EXPIRY_MAX).await;
    }
    // Its mailbox goes just before the first of these messages runs out.
    let days = u64::try_from(EXPIRY_MAX.as_millis()).unwrap();
    here.at(days + 150).sweep().await.unwrap();
    // The other mailbox gets a new name between two messages for it.
    here.at(days + 160).rename(&api, &hub).await.unwrap();
    here.queue(days + 170, &message((1, "ghost"), (1, "hub")), EXPIRY_MAX)
        .await;

    let Unended { mailboxes, queues } = here.store.unended(&key(1)).await.unwrap();
    let left: Vec<_> = mailboxes.iter().map(|it| &it.name).collect();
    assert_eq!(left, [&hub]);
    let share = |from: &str| Share {
        mailbox: None,
        name: name(from),
        messages: 1,
    };
    assert_eq!(queues.len(), 2, "{queues:?}");
    for queue in queues {
        assert_eq!(queue.senders, [share("web"), share("ghost")]);
    }
}

/// All copies of one say the same, so that they can be put together. A copy from another machine does not
/// say it: nothing of that is kept once the message has ended.
#[tokio::test]
async fn a_copy_of_a_broadcast_says_which_one_it_is_of() {
    let mut here = Here::new().await;
    let copies = [copy((1, "web"), (1, "api")), copy((1, "web"), (2, "db"))];
    let broadcast = MessageId::random();
    let kept = here.at(100).queue_copies(broadcast, &copies, EXPIRY_MAX);
    kept.await.unwrap();
    // Also once it is in the mailbox here.
    here.handed(200, &copies[0], EXPIRY_MAX).await;
    let alone = here
        .queue(300, &message((1, "web"), (1, "api")), EXPIRY_MAX)
        .await;
    let other = copy((2, "db"), (1, "api"));
    let (own, from) = (key(1), key(2));
    let received = here.at(400).receive(&own, &from, &other, SOON, &LIMITS);
    assert_eq!(received.await.unwrap(), Received::Accepted);

    for copy in &copies {
        let track = here.track(copy.message().id).await;
        assert_eq!(track.broadcast, Some(broadcast));
    }
    assert_eq!(here.track(alone).await.broadcast, None);
    assert_eq!(here.track(other.message().id).await.broadcast, None);
}
