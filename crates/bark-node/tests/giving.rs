//! Files that another machine fetches from this one: a real node there, and one that only does as the test says.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::time::Duration;

use bark_link::{Fetching, LinkError, No, Run};
use bark_node::{Client, Reply, Request, Sent};
use bark_proto::{Frame, MessageId, Refusal, Text};
use bark_testkit::wait::{DEADLINE, LONG};
use tokio::time::{Instant, timeout};

use common::*;

const FILES_CHANGED: Refusal = Refusal::FilesChanged;

/// `desk` has a session `api` and the files, and `laptop` has a session `web`.
struct Two {
    desk: Computer,
    laptop: Computer,
    api: Client,
    web: Client,
}

impl Two {
    async fn new() -> Self {
        let (desk, laptop) = (Computer::new("").await, Computer::new("").await);
        desk.pairs_with(&laptop).await;
        let (api, web) = (desk.session("api").await, laptop.session("web").await);
        Self {
            desk,
            laptop,
            api,
            web,
        }
    }
}

fn plain(to: &str, id: MessageId) -> Request {
    Request::Send {
        to: vec![(to.parse().unwrap(), id)],
        text: Text::from("hello"),
        content_type: None,
        in_reply_to: None,
        forward: None,
        no_hurry: false,
        quiet: Vec::new(),
    }
}

#[tokio::test]
async fn a_message_crosses_with_its_files_and_its_end_comes_back() {
    let mut two = Two::new().await;
    two.desk.writes(&some());
    let id = MessageId::random();
    let request = two.desk.send(&[("web@laptop", id)]);
    sends(&mut two.api, &request).await;
    until_there(&mut two.web, id).await;
    assert!(tree(&two.laptop.arrived(id)) == as_made(&some()));
    // Nothing was copied where they came from.
    two.desk.nothing_stays().await;
    ack(&mut two.web, id).await;
    let end = Instant::now() + DEADLINE;
    while sends(&mut two.api, &request).await != [Sent::Acked] {
        assert!(Instant::now() < end, "its sender does not hear of the end");
    }
}

/// Its files come before it, by another way than a message without any.
#[tokio::test]
async fn d23_a_message_with_files_has_the_id_of_the_mailbox_that_sent_it() {
    let mut two = Two::new().await;
    two.desk.writes(&some());
    let [id, without] = [(); 2].map(|()| MessageId::random());
    sends(&mut two.api, &two.desk.send(&[("web@laptop", id)])).await;
    until_there(&mut two.web, id).await;
    sends(&mut two.api, &plain("web@laptop", without)).await;
    until_there(&mut two.web, without).await;
    let all = inbox(&mut two.web).await;
    let of = |id| &all.iter().find(|it| it.message.id == id).unwrap().message;
    let its = of(id).from_id.expect("a mailbox has an id");
    assert_eq!(of(without).from_id, Some(its));

    let sender = (of(id).from_machine, "api".parse().unwrap(), its);
    let asked = Request::NewOwners(vec![sender.clone()]);
    let nobody = ask(&mut two.web, asked.clone()).await;
    assert_eq!(nobody, Reply::NewOwners(vec![]));
    let mut next = two.desk.session("next").await;
    for (client, name) in [(&mut two.api, "front"), (&mut next, "api")] {
        let renamed = ask(client, Request::Rename(name.parse().unwrap())).await;
        assert!(matches!(renamed, Reply::Renamed(_)), "{renamed:?}");
    }
    let another = ask(&mut two.web, asked).await;
    assert_eq!(another, Reply::NewOwners(vec![sender]));
}

#[tokio::test]
async fn one_message_goes_to_sessions_of_both_machines() {
    let mut two = Two::new().await;
    let mut near = two.desk.session("near").await;
    two.desk.writes(&some());
    let ids = [(); 2].map(|()| MessageId::random());
    let to = [("near", ids[0]), ("web@laptop", ids[1])];
    let sent = sends(&mut two.api, &two.desk.send(&to)).await;
    assert_eq!(sent[0], Sent::Delivered);
    until_there(&mut two.web, ids[1]).await;
    assert!(tree(&two.laptop.arrived(ids[1])) == as_made(&some()));
    until_there(&mut near, ids[0]).await;
    assert!(tree(&two.desk.arrived(ids[0])) == as_made(&some()));
    assert!(!two.desk.arrived(ids[1]).exists());
}

/// Nothing is copied here for a session there, so the disk here needs no room for it.
#[tokio::test]
async fn a_full_disk_here_does_not_hold_up_what_only_goes_to_another_machine() {
    let desk = Computer::new("files_leave_free = 9000000000000000000").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    let _near = desk.session("near").await;
    desk.writes(&[("a", b"one".to_vec())]);
    let [here, there] = [(); 2].map(|()| MessageId::random());
    let both = desk.send(&[("near", here), ("web@raw", there)]);
    match ask(&mut api, both).await {
        Reply::Rejected(why) => assert!(why.contains("no room"), "{why}"),
        other => panic!("{other:?}"),
    }
    sends(&mut api, &desk.send(&[("web@raw", there)])).await;
    assert_eq!(id_of(&raw.hears().await), there);
}

/// One of two sessions there has to act, and the other one only needs to know.
#[tokio::test]
async fn a_copy_with_files_is_in_no_hurry_on_the_other_machine_too() {
    let mut two = Two::new().await;
    let mut db = two.laptop.session("db").await;
    two.desk.writes(&some());
    let [web, copy] = [(); 2].map(|()| MessageId::random());
    let mut request = two.desk.send(&[("web@laptop", web), ("db@laptop", copy)]);
    let Request::SendFiles { quiet, .. } = &mut request else {
        unreachable!()
    };
    *quiet = vec![copy];
    sends(&mut two.api, &request).await;
    for (client, id, is_quiet) in [(&mut two.web, web, false), (&mut db, copy, true)] {
        until_there(client, id).await;
        let message = &inbox(client).await[0].message;
        assert_eq!((message.id, message.no_hurry), (id, is_quiet));
        assert!(tree(&two.laptop.arrived(id)) == as_made(&some()));
    }
}

/// Each of them has something for the other, all at once.
#[tokio::test]
async fn many_messages_with_files_cross_both_ways() {
    let mut two = Two::new().await;
    two.desk.writes(&some());
    two.laptop.writes(&[("b", bytes(3 * MIB))]);
    let ids = [(); 6].map(|()| MessageId::random());
    for id in &ids[..3] {
        sends(&mut two.api, &two.desk.send(&[("web@laptop", *id)])).await;
    }
    for id in &ids[3..] {
        sends(&mut two.web, &two.laptop.send(&[("api@desk", *id)])).await;
    }
    for id in &ids[..3] {
        until_there(&mut two.web, *id).await;
        assert!(tree(&two.laptop.arrived(*id)) == as_made(&some()));
    }
    for id in &ids[3..] {
        until_there(&mut two.api, *id).await;
        assert!(tree(&two.desk.arrived(*id)).contains_key("b"));
    }
    // In the order in which they were sent.
    let arrived = inbox(&mut two.web).await;
    let arrived: Vec<_> = arrived.iter().map(|it| it.message.id).collect();
    assert_eq!(arrived, ids[..3]);
}

/// Without questions on their way at once each would take as long as an answer does.
#[tokio::test]
async fn a_thousand_small_files_cross() {
    let mut two = Two::new().await;
    let names: Vec<_> = (0..1000).map(|it| format!("{}/{it}", it % 40)).collect();
    let files: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), name.as_bytes().to_vec()))
        .collect();
    two.desk.writes(&files);
    let id = MessageId::random();
    sends(&mut two.api, &two.desk.send(&[("web@laptop", id)])).await;
    until_there(&mut two.web, id).await;
    assert!(tree(&two.laptop.arrived(id)) == as_made(&files));
}

/// The folder is known also after a restart, and so is what the other machine has already.
#[tokio::test]
async fn it_crosses_when_the_sender_was_off_meanwhile() {
    let mut two = Two::new().await;
    two.desk.writes(&some());
    two.laptop.stop().await;
    let id = MessageId::random();
    let sent = sends(&mut two.api, &two.desk.send(&[("web@laptop", id)])).await;
    assert_eq!(sent, [Sent::Queued]);
    drop(two.api);
    two.desk.stop().await;
    two.laptop.start().await;
    two.desk.start().await;
    let mut web = two.laptop.session("web").await;
    until_there(&mut web, id).await;
    assert!(tree(&two.laptop.arrived(id)) == as_made(&some()));
}

/// Not one byte of what is there now leaves.
#[tokio::test]
async fn what_is_not_any_more_as_it_was_sent_ends_the_message() {
    type Change = fn(&Computer);
    let changes: [(&str, Change); 7] = [
        ("other bytes", |it| {
            it.writes(&[("docs/a", b"SECRET".to_vec())])
        }),
        ("another size", |it| {
            it.writes(&[("docs/a", b"SECRET!".to_vec())])
        }),
        ("gone", |it| {
            fs::remove_file(it.work().join("docs/a")).unwrap()
        }),
        ("a link", |it| {
            let at = it.work().join("docs/a");
            fs::rename(&at, it.work().join("docs/b")).unwrap();
            symlink("b", at).unwrap();
        }),
        ("a folder above is a link", |it| {
            fs::rename(it.work().join("docs"), it.work().join("other")).unwrap();
            symlink("other", it.work().join("docs")).unwrap();
        }),
        ("the folder is another one", |it| {
            fs::rename(it.work(), it.work().with_extension("old")).unwrap();
            it.writes(&[("docs/a", b"public".to_vec())]);
        }),
        ("the folder is a link to one with the same", |it| {
            fs::rename(it.work(), it.work().with_extension("old")).unwrap();
            it.writes(&[("docs/a", b"public".to_vec())]);
            let same = it.work().with_extension("same");
            fs::rename(it.work(), &same).unwrap();
            symlink(same, it.work()).unwrap();
        }),
    ];
    for (what, change) in changes {
        let desk = Computer::new("").await;
        let mut raw = Giver::of(&desk, "raw").await;
        let mut api = desk.session("api").await;
        desk.writes(&[("docs/a", b"public".to_vec())]);
        let id = MessageId::random();
        sends(&mut api, &desk.send(&[("web@raw", id)])).await;
        let offered = raw.hears().await;
        assert!(matches!(offered, Frame::Message { .. }), "{what}");
        change(&desk);
        let mut fetching = raw.fetches(id).await.unwrap();
        fetching.ask(run(0, 0, 1)).await.unwrap();
        let piece = fetching.piece(6).await.unwrap();
        assert_eq!(piece, Err(No::Changed), "{what}");
        let notice = until_noticed(&mut api).await;
        assert_eq!((notice.id, notice.reason), (id, Some(FILES_CHANGED.into())));
        // Whoever asks again hears that it is over.
        let mut fetching = raw.fetches(id).await.unwrap();
        fetching.ask(run(0, 0, 1)).await.unwrap();
        assert_eq!(fetching.piece(6).await.unwrap(), Err(No::Over), "{what}");
    }
}

/// It learns nothing of which messages there are.
#[tokio::test]
async fn another_machine_gets_the_same_answer_as_for_a_message_that_nobody_sent() {
    let desk = Computer::new("").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut other = Giver::of(&desk, "other").await;
    let mut api = desk.session("api").await;
    desk.writes(&some());
    let (id, plain_id, here) = (
        MessageId::random(),
        MessageId::random(),
        MessageId::random(),
    );
    sends(&mut api, &desk.send(&[("web@raw", id), ("api", here)])).await;
    sends(&mut api, &plain("web@other", plain_id)).await;
    assert!(matches!(raw.hears().await, Frame::Message { .. }));
    for id in [id, here, plain_id, MessageId::random()] {
        let mut fetching = other.fetches(id).await.unwrap();
        fetching.ask(run(0, 0, 1)).await.unwrap();
        assert_eq!(fetching.piece(3).await.unwrap(), Err(No::NotForYou));
    }
}

/// Numbers that were never offered are no reason to say that the files have changed.
#[tokio::test]
async fn a_question_for_nothing_ends_only_the_connection() {
    let desk = Computer::new("").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    desk.writes(&[("a", b"one".to_vec())]);
    let id = MessageId::random();
    sends(&mut api, &desk.send(&[("web@raw", id)])).await;
    assert!(matches!(raw.hears().await, Frame::Message { .. }));
    for wrong in [
        run(1, 0, 1),
        run(0, 1, 1),
        run(u32::MAX, u32::MAX, u32::MAX),
    ] {
        let mut fetching = raw.fetches(id).await.unwrap();
        fetching.ask(wrong).await.unwrap();
        assert!(fetching.piece(3).await.is_err());
    }
    assert_eq!(notices(&mut api).await, []);
    let mut fetching = raw.fetches(id).await.unwrap();
    fetching.ask(run(0, 0, 1)).await.unwrap();
    assert_eq!(fetching.piece(3).await.unwrap().unwrap(), b"one");
}

/// The connection does not live longer than the message, whatever the other machine does.
#[tokio::test]
async fn the_time_of_the_message_ends_the_giving() {
    let desk = Computer::new("message_ttl = \"3s\"").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    desk.writes(&some());
    let id = MessageId::random();
    sends(&mut api, &desk.send(&[("web@raw", id)])).await;
    assert!(matches!(raw.hears().await, Frame::Message { .. }));
    let mut fetching = raw.fetches(id).await.unwrap();
    fetching.ask(run(0, 0, 1)).await.unwrap();
    fetching.piece(3).await.unwrap().unwrap();
    // It asks for nothing more.
    let ended = timeout(DEADLINE, fetching.piece(3)).await;
    assert!(ended.expect("it stays open").is_err());
}

/// Each to another session, so that no order holds them up.
#[tokio::test]
async fn messages_without_files_go_on_beside_those_with() {
    let desk = Computer::new("").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    desk.writes(&[("a", b"one".to_vec())]);
    let mut with = Vec::new();
    for number in 0..20 {
        let id = MessageId::random();
        let to = format!("a{number}@raw");
        sends(&mut api, &desk.send(&[(&to, id)])).await;
        with.push(id);
    }
    let mut without = Vec::new();
    for number in 0..15 {
        let id = MessageId::random();
        sends(&mut api, &plain(&format!("b{number}@raw"), id)).await;
        without.push(id);
    }
    // One with files, and all without.
    for expected in with[..1].iter().chain(&without) {
        assert_eq!(id_of(&raw.hears().await), *expected);
    }
    raw.sees_nothing().await;
    // The others with files come one after the other.
    for pair in with.windows(2) {
        raw.say(Frame::Accepted { id: pair[0] }).await;
        assert_eq!(id_of(&raw.hears().await), pair[1]);
        raw.sees_nothing_for(Duration::from_millis(50)).await;
    }
}

/// The older one waits behind a message without files. When that is gone, it would be the first of those with files.
#[tokio::test]
async fn one_that_becomes_the_first_waits_for_the_one_on_its_way() {
    let desk = Computer::new("").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    desk.writes(&[("a", b"one".to_vec())]);
    let [before, older, newer] = [(); 3].map(|()| MessageId::random());
    sends(&mut api, &plain("web@raw", before)).await;
    sends(&mut api, &desk.send(&[("web@raw", older)])).await;
    sends(&mut api, &desk.send(&[("db@raw", newer)])).await;
    for expected in [before, newer] {
        assert_eq!(id_of(&raw.hears().await), expected);
    }
    raw.say(Frame::Accepted { id: before }).await;
    raw.sees_nothing().await;
    raw.say(Frame::Accepted { id: newer }).await;
    assert_eq!(id_of(&raw.hears().await), older);
}

/// The other machine says nothing about it then.
#[tokio::test]
async fn one_whose_time_is_over_does_not_hold_up_the_next_one_with_files() {
    let desk = Computer::new("message_ttl = \"2s\"").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    desk.writes(&[("a", b"one".to_vec())]);
    let [over, next] = [(); 2].map(|()| MessageId::random());
    sends(&mut api, &desk.send(&[("web@raw", over)])).await;
    assert_eq!(id_of(&raw.hears().await), over);
    raw.sees_nothing_for(Duration::from_millis(2100)).await;
    sends(&mut api, &desk.send(&[("db@raw", next)])).await;
    assert_eq!(id_of(&raw.hears().await), next);
}

fn id_of(frame: &Frame) -> MessageId {
    match frame {
        Frame::Message { signed, .. } => signed.id,
        other => panic!("{other:?}"),
    }
}

/// Somebody who dials again and again does not have a large file read each time. With other bytes in its second piece,
/// a file that was read anew would be refused.
#[tokio::test]
async fn what_was_read_for_a_connection_is_there_for_the_next_one() {
    let desk = Computer::new("").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    let mut file = bytes(MIB + 3);
    desk.writes(&[("a", file.clone())]);
    let id = MessageId::random();
    sends(&mut api, &desk.send(&[("web@raw", id)])).await;
    assert!(matches!(raw.hears().await, Frame::Message { .. }));
    let first = bark_files::length(file.len() as u64, 0).unwrap();
    for _ in 0..3 {
        let mut fetching = raw.fetches(id).await.unwrap();
        fetching.ask(run(0, 0, 1)).await.unwrap();
        fetching.piece(first).await.unwrap().unwrap();
        drop(fetching);
        file[MIB] ^= 1;
        desk.writes(&[("a", file.clone())]);
        file[MIB] ^= 1;
    }
    // Those bytes do not leave.
    let mut fetching = raw.fetches(id).await.unwrap();
    fetching.ask(run(0, 1, 1)).await.unwrap();
    let second = bark_files::length(file.len() as u64, 1).unwrap();
    assert_eq!(fetching.piece(second).await.unwrap(), Err(No::Changed));
}

/// Whether the node has anything open of what its sessions work in. Then its disk could not be unmounted.
fn is_open(computer: &Computer) -> bool {
    let work = computer.work();
    let open = fs::read_dir("/proc/self/fd").unwrap().flatten();
    open.filter_map(|it| fs::read_link(it.path()).ok())
        .any(|it| it.starts_with(&work))
}

#[tokio::test]
#[cfg_attr(not(target_os = "linux"), ignore = "it needs /proc")]
async fn nothing_of_the_folder_is_open_when_nobody_asks_for_it() {
    type End = &'static str;
    let ends: [End; 3] = ["the connection ends", "the files change", "it is refused"];
    for how in ends {
        let desk = Computer::new("").await;
        let mut raw = Giver::of(&desk, "raw").await;
        let mut api = desk.session("api").await;
        desk.writes(&some());
        let id = MessageId::random();
        sends(&mut api, &desk.send(&[("web@raw", id)])).await;
        assert!(matches!(raw.hears().await, Frame::Message { .. }));
        assert!(!is_open(&desk), "{how}");
        let mut fetching = raw.fetches(id).await.unwrap();
        fetching.ask(run(0, 0, 1)).await.unwrap();
        fetching.piece(3).await.unwrap().unwrap();
        assert!(is_open(&desk), "{how}");
        // It holds the connection, except in the first one.
        let held = match how {
            "the connection ends" => {
                drop(fetching);
                None
            }
            "the files change" => {
                desk.writes(&[("a", b"two".to_vec())]);
                fetching.ask(run(0, 0, 1)).await.unwrap();
                assert_eq!(fetching.piece(3).await.unwrap(), Err(No::Changed));
                Some(fetching)
            }
            _ => {
                let reason = BAD_FILES;
                raw.say(Frame::Refused { id, reason }).await;
                Some(fetching)
            }
        };
        soon(how, || !is_open(&desk)).await;
        drop(held);
    }
}

/// It is looked at each time as if it had never been open.
#[tokio::test]
async fn another_folder_at_its_place_is_seen_also_between_two_connections() {
    let desk = Computer::new("").await;
    let mut raw = Giver::of(&desk, "raw").await;
    let mut api = desk.session("api").await;
    desk.writes(&[("a", b"one".to_vec())]);
    let id = MessageId::random();
    sends(&mut api, &desk.send(&[("web@raw", id)])).await;
    assert!(matches!(raw.hears().await, Frame::Message { .. }));
    for expected in [Ok(b"one".to_vec()), Err(No::Changed)] {
        let mut fetching = raw.fetches(id).await.unwrap();
        fetching.ask(run(0, 0, 1)).await.unwrap();
        assert_eq!(fetching.piece(3).await.unwrap(), expected);
        drop(fetching);
        if expected.is_ok() {
            fs::rename(desk.work(), desk.work().with_extension("old")).unwrap();
            desk.writes(&[("a", b"one".to_vec())]);
        }
    }
}

/// As on a slow disk: whatever is read waits for the one thread that there is for it, and that one is taken. After a
/// minute without a word the other machine would give up.
#[test]
fn who_waits_for_long_hears_that_it_takes_a_while() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .max_blocking_threads(1)
        .enable_all()
        .build();
    runtime.unwrap().block_on(async {
        let desk = Computer::new("").await;
        let mut raw = Giver::of(&desk, "raw").await;
        let mut api = desk.session("api").await;
        desk.writes(&[("a", b"one".to_vec())]);
        let id = MessageId::random();
        sends(&mut api, &desk.send(&[("web@raw", id)])).await;
        assert!(matches!(raw.hears().await, Frame::Message { .. }));
        let slow = Duration::from_secs(65);
        let start = Instant::now();
        let taken = tokio::task::spawn_blocking(move || std::thread::sleep(slow));
        let mut fetching = raw.fetches(id).await.unwrap();
        fetching.ask(run(0, 0, 1)).await.unwrap();
        assert_eq!(fetching.piece(3).await.unwrap().unwrap(), b"one");
        assert!(start.elapsed() >= slow);
        taken.await.unwrap();
    });
}

/// The user's other programs, and other sessions, are not held up.
#[tokio::test]
async fn questions_are_answered_while_files_cross() {
    let mut two = Two::new().await;
    two.desk.writes(&[("a", bytes(128 * MIB))]);
    let id = MessageId::random();
    sends(&mut two.api, &two.desk.send(&[("web@laptop", id)])).await;
    let mut asked = 0;
    let end = Instant::now() + LONG;
    while inbox(&mut two.web).await.is_empty() {
        assert!(Instant::now() < end, "it does not arrive");
        for client in [&mut two.api, &mut two.web] {
            let answer = timeout(Duration::from_secs(2), client.ask(&Request::Who)).await;
            answer.expect("it is held up").unwrap();
        }
        // One that is sent now is there before the files.
        if asked == 0 {
            let id = MessageId::random();
            sends(&mut two.web, &plain("api@desk", id)).await;
            until_there(&mut two.api, id).await;
            assert!(
                inbox(&mut two.web).await.is_empty(),
                "the files were faster"
            );
        }
        asked += 1;
    }
    assert!(asked > 3, "{asked}");
}

fn run(file: u32, first: u32, pieces: u32) -> Run {
    Run {
        file,
        first,
        pieces,
    }
}

impl Giver {
    /// It can fetch too.
    async fn fetches(&mut self, id: MessageId) -> Result<Fetching, LinkError> {
        let keeper = self.keeper.as_mut().unwrap();
        let fetching = keeper.fetch(self.link.0, id);
        timeout(LONG, fetching)
            .await
            .expect("it does not get there")
    }
}
