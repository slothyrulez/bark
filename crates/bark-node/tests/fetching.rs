//! Files that come from another machine. That one only does as the test says.

mod common;

use std::fs;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use bark_files::{Found, Given, Limits, Received};
use bark_link::No;
use bark_node::Request;
use bark_proto::{Frame, MachineKey, MessageId, Refusal, SentFile};
use bark_testkit::wait::DEADLINE;
use tokio::time::timeout;

use common::*;

#[tokio::test]
async fn a_message_is_accepted_when_its_files_are_there() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;

    let giving = giver.is_asked().await;
    assert_eq!(giving.message(), id);
    assert_eq!(
        inbox(&mut web).await.len(),
        0,
        "it is not there before its files"
    );
    assert!(!computer.arrived(id).exists());
    let mut given = Given::new(folder, found);
    assert!(giver.gives(giving, &mut given, usize::MAX).await);

    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert_eq!(inbox(&mut web).await[0].message.id, id);
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
    assert!(!computer.half(&giver.key(), id).exists(), "it is settled");
}

/// Of 1 + 6 pieces none comes twice but those that were on their way.
#[tokio::test]
async fn it_goes_on_after_each_piece_that_a_connection_ends_with() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let mut given = Given::new(folder, found);
    let mut cuts = 0;
    loop {
        let giving = giver.is_asked().await;
        // Each one brings one piece further.
        if giver.gives(giving, &mut given, 2).await {
            break;
        }
        cuts += 1;
        assert!(cuts < 8, "it does not go on");
    }
    assert!(cuts > 1);
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
    assert!(giver.given <= 7 + 2 * cuts, "{} pieces", giver.given);
}

#[tokio::test]
async fn it_goes_on_after_the_node_or_the_link_was_away() {
    let mut computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let mut given = Given::new(folder, found.clone());
    let giving = giver.is_asked().await;
    assert!(!giver.gives(giving, &mut given, 3).await);

    drop(web);
    computer.stop().await;
    computer.start().await;
    giver.until_connected().await;
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(!giver.gives(giving, &mut given, 2).await);

    giver.leave().await;
    giver.connect().await;
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
    assert!(giver.given <= 7 + 5, "{} pieces", giver.given);
}

#[tokio::test]
async fn what_can_never_arrive_is_refused_before_anything_is_fetched() {
    let computer = Computer::new("files_max_bytes = 1000").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let file = |name: &str, bytes| SentFile {
        name: name.into(),
        bytes,
        hash: [7; 32].into(),
    };
    let limits = bark_files::Limits::default();
    let many = (0..=limits.files).map(|it| file(&it.to_string(), 1));
    let folders = ["x"; 3].map(|it| it.repeat(250)).join("/");
    let long = (0..=limits.names / 750).map(|it| file(&format!("{folders}/{it}"), 1));
    let deep = (0..=limits.folders / 3).map(|it| file(&format!("{it}/b/c/a"), 1));
    for (to, files, reason) in [
        ("nobody", vec![file("a", 1)], Refusal::UnknownRecipient),
        ("web", vec![file("a", 1001)], Refusal::FilesTooLarge),
        (
            "web",
            vec![file("a", 600), file("b", 600)],
            Refusal::FilesTooLarge,
        ),
        (
            "web",
            vec![file("a", u64::MAX), file("b", 2)],
            Refusal::FilesTooLarge,
        ),
        ("web", many.collect(), Refusal::FilesTooLarge),
        ("web", long.collect(), Refusal::FilesTooLarge),
        ("web", deep.collect(), Refusal::FilesTooLarge),
        ("web", vec![file("../a", 1)], BAD_FILES),
        ("web", vec![file("/a", 1)], BAD_FILES),
        ("web", vec![file("a", 1), file("A", 1)], BAD_FILES),
        // The hash is not that of nothing.
        ("web", vec![file("a", 0)], BAD_FILES),
    ] {
        let id = MessageId::random();
        giver.offers(to, id, files).await;
        assert_eq!(giver.hears().await, refused(id, reason));
    }
    computer.nothing_stays().await;
}

#[tokio::test]
async fn while_files_flow_the_same_message_changes_nothing_and_another_one_waits() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    for _ in 0..10 {
        giver.offers("web", id, sent(&found)).await;
    }
    for _ in 0..3 {
        let other = MessageId::random();
        giver.offers("web", other, sent(&found)).await;
        let busy = refused(other, ONE_AT_A_TIME);
        assert_eq!(giver.hears().await, busy);
    }
    // One without files goes on.
    let plain = MessageId::random();
    let signed = Box::new(giver.message("web", plain, Vec::new()));
    let expires_in = MINUTE;
    giver.say(Frame::Message { expires_in, signed }).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id: plain });

    let mut given = Given::new(folder, found.clone());
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    giver.sees_nothing().await;
    // Once it is there, it is known.
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id });
    assert_eq!(inbox(&mut web).await.len(), 2);
    assert_eq!(giver.given, 7);
}

/// The first time it is asked for once more.
#[tokio::test]
async fn pieces_that_do_not_fit_end_the_message_for_good() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (_, found) = giver.makes(&[("a", bytes(1000))]);
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let mut giving = giver.is_asked().await;
    for _ in 0..2 {
        assert_eq!(giving.asked().await.unwrap().unwrap().file, 0);
        giving.give(&[1; 1000]).await.unwrap();
    }
    assert_eq!(giver.hears().await, refused(id, BAD_FILES));
    computer.nothing_stays().await;
    assert_eq!(inbox(&mut web).await.len(), 0);
}

#[tokio::test]
async fn when_the_other_machine_ends_it_nothing_half_stays() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let mut given = Given::new(folder, found.clone());
    for no in [No::Changed, No::Over, No::NotForYou] {
        let id = MessageId::random();
        giver.offers("web", id, sent(&found)).await;
        let giving = giver.is_asked().await;
        assert!(!giver.gives(giving, &mut given, 2).await);
        let giving = giver.is_asked().await;
        assert!(computer.half(&giver.key(), id).exists());
        giving.no(no).await;
        computer.nothing_stays().await;
        giver.sees_nothing().await;
    }
}

/// Also with a machine that says nothing.
#[tokio::test]
async fn when_the_time_of_a_message_ends_its_files_and_its_connection_go() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (_, found) = giver.makes(&some());
    // On a busy machine the first one may be over before its files are asked for.
    let mut short = Duration::from_secs(2);
    let mut giving = loop {
        let id = MessageId::random();
        giver.offers_for(short, "web", id, sent(&found)).await;
        match timeout(short, giver.is_asked()).await {
            Ok(giving) => break giving,
            Err(_) => short *= 2,
        }
        assert!(short < DEADLINE, "its files are never asked for");
    };
    let ended = async { while let Ok(Some(_)) = giving.asked().await {} };
    timeout(DEADLINE, ended).await.expect("it stays open");
    computer.nothing_stays().await;
    giver.sees_nothing().await;
}

#[tokio::test]
async fn a_mailbox_that_fills_meanwhile_costs_no_second_fetch() {
    let computer = Computer::new("mailbox_max_messages = 2").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    let plain = MessageId::random();
    let signed = Box::new(giver.message("web", plain, Vec::new()));
    let expires_in = MINUTE;
    giver.say(Frame::Message { expires_in, signed }).await;
    assert_eq!(giver.hears().await, Frame::Accepted { id: plain });

    let mut given = Given::new(folder, found.clone());
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, refused(id, Refusal::MailboxFull));
    assert!(!computer.arrived(id).exists());
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, refused(id, Refusal::MailboxFull));

    ack(&mut web, plain).await;
    // The receipt of that.
    assert!(matches!(giver.hears().await, Frame::Receipt { .. }));
    giver.offers("web", id, sent(&found)).await;
    let Seen::Said(frame) = giver.sees().await else {
        panic!("it fetches again");
    };
    assert_eq!(frame, Frame::Accepted { id });
    assert!(tree(&computer.arrived(id)) == as_made(&some()));
}

/// Files that wait, files whose message has ended, and half ones.
#[tokio::test]
async fn all_that_is_kept_from_one_machine_has_a_limit() {
    let computer = Computer::new("files_from_a_machine = 2500").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let mut web = computer.session("web").await;
    let (folder, found) = giver.makes(&[("a", bytes(1000))]);
    let mut given = Given::new(folder, found.clone());
    for ends in [true, false] {
        let id = MessageId::random();
        giver.offers("web", id, sent(&found)).await;
        let giving = giver.is_asked().await;
        assert!(giver.gives(giving, &mut given, usize::MAX).await);
        assert_eq!(giver.hears().await, Frame::Accepted { id });
        if ends {
            ack(&mut web, id).await;
            assert!(matches!(giver.hears().await, Frame::Receipt { .. }));
        }
    }
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, refused(id, NO_ROOM));

    // Another machine has its own.
    let mut other = Giver::of(&computer, "other").await;
    let (folder, found) = other.makes(&[("a", bytes(1000))]);
    other.offers("web", id, sent(&found)).await;
    let giving = other.is_asked().await;
    let mut given = Given::new(folder, found);
    assert!(other.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(other.hears().await, Frame::Accepted { id });
}

#[tokio::test]
async fn without_room_on_the_disk_it_is_tried_again() {
    let computer = Computer::new("files_leave_free = 9000000000000000000").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (_, found) = giver.makes(&some());
    let id = MessageId::random();
    for _ in 0..2 {
        giver.offers("web", id, sent(&found)).await;
        assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    }
    computer.nothing_stays().await;
}

#[tokio::test]
async fn after_its_rest_a_message_is_looked_at_again() {
    let mut computer = Computer::new("files_from_a_machine = 1500").await;
    let mut giver = Giver::of(&computer, "raw").await;
    computer.stop().await;
    let rest = Duration::from_secs(1);
    computer.rests = Some((rest, 60 * MINUTE));
    computer.start().await;
    giver.until_connected().await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&[("a", bytes(1000))]);
    let mut given = Given::new(folder, found.clone());
    let [first, id] = [(); 2].map(|()| MessageId::random());
    giver.offers("web", first, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, Frame::Accepted { id: first });
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    fs::remove_dir_all(computer.arrived(first)).unwrap();
    tokio::time::sleep(rest).await;
    giver.offers("web", id, sent(&found)).await;
    giver.is_asked().await;
}

/// A disk that damages what is written, each time. One that has no room is looked at again at once here.
#[tokio::test]
async fn what_is_damaged_three_times_rests_for_long() {
    let mut computer = Computer::new("files_from_a_machine = 1048582").await;
    let mut giver = Giver::of(&computer, "raw").await;
    computer.stop().await;
    computer.rests = Some((Duration::ZERO, 60 * MINUTE));
    computer.start().await;
    giver.until_connected().await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&[("a", bytes(MIB + 3))]);
    let mut given = Given::new(folder, found.clone());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let half = computer.half(&giver.key(), id);
    let giving = giver.is_asked().await;
    assert!(!giver.gives(giving, &mut given, 1).await);
    for _ in 0..3 {
        // One of the two pieces is there, and the other one is asked for.
        let giving = giver.is_asked().await;
        damage(&half);
        assert!(giver.gives(giving, &mut given, usize::MAX).await);
    }
    assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    giver.offers("web", id, sent(&found)).await;
    assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    // It is only this one that rests.
    let other = MessageId::random();
    fs::remove_dir_all(&half).unwrap();
    giver.offers("web", other, sent(&found)).await;
    giver.is_asked().await;
}

/// Other bytes in both pieces of the one file.
fn damage(half: &Path) {
    let files = half.join("files");
    let name = tree(&files).into_keys().next().unwrap();
    let file = fs::OpenOptions::new().write(true).open(files.join(name));
    let file = file.unwrap();
    for piece in [0, MIB as u64] {
        file.write_all_at(b"bad", piece).unwrap();
    }
}

/// Two that take turns do not wake each other: each time, all that is there would be read.
#[tokio::test]
async fn each_message_without_room_rests() {
    let computer = Computer::new("files_from_a_machine = 1500").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&[("a", bytes(1000))]);
    let mut given = Given::new(folder, found.clone());
    let [first, one, two, last] = [(); 4].map(|()| MessageId::random());
    giver.offers("web", first, sent(&found)).await;
    let giving = giver.is_asked().await;
    assert!(giver.gives(giving, &mut given, usize::MAX).await);
    assert_eq!(giver.hears().await, Frame::Accepted { id: first });
    for id in [one, two] {
        giver.offers("web", id, sent(&found)).await;
        assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    }
    // Now there is room.
    fs::remove_dir_all(computer.arrived(first)).unwrap();
    for id in [one, two] {
        giver.offers("web", id, sent(&found)).await;
        assert_eq!(giver.hears().await, refused(id, NO_ROOM));
    }
    giver.offers("web", last, sent(&found)).await;
    giver.is_asked().await;
}

/// The disk has room for one of them, but not for both.
#[tokio::test]
async fn two_machines_do_not_get_the_same_room() {
    let room = {
        let at = rustix::fs::statvfs(std::env::temp_dir()).unwrap();
        at.f_bavail * at.f_frsize
    };
    // Nothing of it is written.
    let size = 1024 * MIB as u64;
    // Other programs may use some of it meanwhile.
    let free = room.saturating_sub(size + size / 2);
    let computer = Computer::new(&format!("files_leave_free = {free}")).await;
    let mut one = Giver::of(&computer, "one").await;
    let mut other = Giver::of(&computer, "other").await;
    let _web = computer.session("web").await;
    let large = || {
        vec![SentFile {
            name: "a".into(),
            bytes: size,
            hash: [7; 32].into(),
        }]
    };
    one.offers("web", MessageId::random(), large()).await;
    let giving = one.is_asked().await;
    let id = MessageId::random();
    other.offers("web", id, large()).await;
    assert_eq!(other.hears().await, refused(id, NO_ROOM));
    drop(giving);
}

#[tokio::test]
async fn what_is_half_of_a_machine_goes_with_its_pairing() {
    let computer = Computer::new("").await;
    let mut giver = Giver::of(&computer, "raw").await;
    let _web = computer.session("web").await;
    let (folder, found) = giver.makes(&some());
    let id = MessageId::random();
    giver.offers("web", id, sent(&found)).await;
    let giving = giver.is_asked().await;
    let mut given = Given::new(folder, found);
    assert!(!giver.gives(giving, &mut given, 2).await);
    soon("it is half", || computer.half(&giver.key(), id).exists()).await;
    let unpair = Request::Unpair("raw".parse().unwrap());
    ask(&mut computer.client().await, unpair).await;
    computer.nothing_stays().await;
}

/// What a kill or a loss of power leaves, at each step of the end.
#[tokio::test]
async fn a_start_puts_right_what_a_kill_left() {
    for is_placed in [true, false] {
        for is_kept in [true, false] {
            let mut computer = Computer::new("").await;
            let mut giver = Giver::of(&computer, "raw").await;
            let web = computer.session("web").await;
            let (folder, found) = giver.makes(&some());
            let id = MessageId::random();
            let mut given = Given::new(folder, found.clone());
            if is_kept {
                giver.offers("web", id, sent(&found)).await;
                let giving = giver.is_asked().await;
                assert!(giver.gives(giving, &mut given, usize::MAX).await);
                assert_eq!(giver.hears().await, Frame::Accepted { id });
            }
            drop(web);
            computer.stop().await;
            if is_kept {
                fs::remove_dir_all(computer.arrived(id)).unwrap();
            }
            takes(&computer, &giver.key(), id, &found, &mut given, is_placed);
            computer.start().await;
            giver.until_connected().await;

            let before = giver.given;
            giver.offers("web", id, sent(&found)).await;
            assert_eq!(giver.hears().await, Frame::Accepted { id });
            assert_eq!(giver.given, before, "nothing is fetched again");
            let mut web = computer.session("web").await;
            assert_eq!(inbox(&mut web).await.len(), 1);
            assert!(tree(&computer.arrived(id)) == as_made(&some()));
            let half = computer.half(&giver.key(), id);
            soon("it is settled", || !half.exists()).await;
        }
    }
}

/// All of it is there, and the node was killed before it settled that.
fn takes(
    computer: &Computer,
    from: &MachineKey,
    id: MessageId,
    found: &[Found],
    given: &mut Given,
    is_placed: bool,
) {
    let data = &computer.folders.data;
    let received = Received::open(&data.join("files"), &data.join("half")).unwrap();
    let until = SystemTime::now() + MINUTE;
    let limits = Limits::default();
    let fetch = received.fetch(from, &id, found.to_vec(), &limits, 0, until);
    let mut fetch = fetch.unwrap();
    while let bark_files::Next::Ask(run) = fetch.next() {
        for number in run.first..run.first + run.pieces {
            let piece = given.piece(run.file, number).unwrap();
            fetch.put(run.file, number, &piece).unwrap();
        }
    }
    let whole = fetch.whole().unwrap();
    if is_placed {
        whole.place().unwrap();
    }
}

#[tokio::test]
async fn half_files_whose_time_is_over_go_at_a_start() {
    let mut computer = Computer::new("").await;
    let giver = Giver::of(&computer, "raw").await;
    computer.stop().await;
    let (_, found) = giver.makes(&some());
    let data = &computer.folders.data;
    let received = Received::open(&data.join("files"), &data.join("half")).unwrap();
    let (over, goes_on) = (MessageId::random(), MessageId::random());
    for (id, until) in [
        (over, SystemTime::now() - MINUTE),
        (goes_on, SystemTime::now() + MINUTE),
    ] {
        let limits = Limits::default();
        let fetch = received.fetch(&giver.key(), &id, found.clone(), &limits, 0, until);
        drop(fetch.unwrap());
    }
    drop(received);
    computer.start().await;
    let half = |id| computer.half(&giver.key(), id);
    soon("it goes", || !half(over).exists()).await;
    assert!(half(goes_on).exists());
}
