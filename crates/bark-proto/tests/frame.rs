use std::time::Duration;

use bark_proto::{
    ALPN, Broadcast, Draft, EXPIRY_MAX, End, FRAME_MAX, Frame, FrameError, FrameReader, MailboxId,
    MessageId, NAME_MAX, Presence, Refusal, SigningKey, TEXT_MAX, Text,
};

fn id() -> MessageId {
    "67e55044-10b1-426f-9247-bb680e5fe0c8".parse().unwrap()
}

fn mailbox() -> MailboxId {
    "01890a5d-ac96-774b-bcce-b302099a8057".parse().unwrap()
}

fn draft(text: &str) -> Draft {
    Draft {
        id: id(),
        from: "api".parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine: SigningKey::from_bytes(&[2; 32]).machine_key(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 1_766_000_000_000,
        content_type: None,
        text: Text::from(text),
    }
}

fn sent(expires_in: Duration, draft: Draft) -> Frame {
    let signed = SigningKey::from_bytes(&[1; 32]).sign(draft).into_message();
    Frame::Message {
        expires_in,
        signed: signed.into(),
    }
}

fn message(text: &str) -> Frame {
    sent(Duration::from_secs(60), draft(text))
}

fn every_frame() -> Vec<Frame> {
    let full = Draft {
        in_reply_to: Some("f47ac10b-58cc-4372-a567-0e02b2c3d479".parse().unwrap()),
        content_type: Some("application/json".parse().unwrap()),
        ..draft(r#"{"ok": true}"#)
    };
    let deep = Draft {
        in_reply_to: Some(id()),
        depth: 21,
        ..draft("again")
    };
    let quiet = Draft {
        broadcast: Some(Broadcast::Quiet),
        ..draft("to all")
    };
    let calm = Draft {
        no_hurry: true,
        ..draft("thank you")
    };
    let known = Draft {
        from_id: Some(mailbox()),
        ..draft("it is me")
    };
    let mut frames = vec![
        message("hi\n\u{1f415}"),
        sent(Duration::from_secs(60), full),
        sent(Duration::from_secs(60), deep),
        sent(Duration::from_secs(60), quiet),
        sent(Duration::from_secs(60), calm),
        sent(Duration::from_secs(60), known),
        Frame::Accepted { id: id() },
    ];
    for reason in [
        Refusal::MailboxFull,
        Refusal::UnknownRecipient,
        Refusal::TooLarge,
        Refusal::BadSignature,
        Refusal::TooDeep,
        Refusal::NotTheirs,
        Refusal::OneAtATime,
        Refusal::NoRoom,
        Refusal::FilesTooLarge,
        Refusal::FilesChanged,
        Refusal::BadFiles,
    ] {
        frames.push(Frame::Refused { id: id(), reason });
    }
    for end in [End::Acked, End::Refused, End::Expired] {
        frames.push(Frame::Receipt { id: id(), end });
    }
    frames.push(Frame::Confirmed { id: id() });
    frames.push(Frame::Who {});
    frames.push(Frame::Sessions {
        sessions: [
            ("api", Presence::Listening),
            ("web", Presence::Running),
            ("db", Presence::Away),
        ]
        .map(|(name, presence)| (name.parse().unwrap(), presence, mailbox()))
        .into(),
        more: 2,
    });
    frames
}

/// `payload` with its length in front.
fn framed(payload: &[u8]) -> Vec<u8> {
    let mut bytes = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
    bytes.extend(payload);
    bytes
}

fn read(bytes: &[u8]) -> Result<Option<Frame>, FrameError> {
    let mut reader = FrameReader::default();
    reader.push(bytes);
    reader.next_frame()
}

/// A change here changes what machines say to each other: it needs a new version in `ALPN`.
#[test]
fn the_encoding_is_known() {
    let written: Vec<_> = every_frame()
        .iter()
        .map(|frame| {
            let bytes = frame.encode().unwrap();
            let (length, payload) = bytes.split_at(4);
            assert_eq!(
                u32::from_be_bytes(length.try_into().unwrap()) as usize,
                payload.len()
            );
            String::from_utf8(payload.to_vec()).unwrap()
        })
        .collect();
    insta::assert_snapshot!(written.join("\n"), @r#"
    {"message":{"expires_in_ms":60000,"signed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","sent_at_ms":1766000000000,"text":"hi\n🐕","signature":"5e7aa577938c406ac524579c668ef569695c9225617c71c6670d04f7eac92f82042ae28fa85c0300e1baa87a963e378277de8aa9aabaaef37063ae6c40698f07"}}}
    {"message":{"expires_in_ms":60000,"signed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","in_reply_to":"f47ac10b-58cc-4372-a567-0e02b2c3d479","sent_at_ms":1766000000000,"content_type":"application/json","text":"{\"ok\": true}","signature":"65bda82aa281929173da794c7157d53372c1ed2b8796fc6ed44f339151c89e138df935798dd3f7d69656d53896e402ea7b4a056b36b21ca9c0315d5fee11ec06"}}}
    {"message":{"expires_in_ms":60000,"signed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","in_reply_to":"67e55044-10b1-426f-9247-bb680e5fe0c8","depth":21,"sent_at_ms":1766000000000,"text":"again","signature":"31efc6af9fd44446c050f19fbd49db9f03554a2587d7f581ff7f63a581a8e772681cea762e35079672c2aded8d51c1f631bfa683924854c648c9eb067ccb4f0f"}}}
    {"message":{"expires_in_ms":60000,"signed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","broadcast":"quiet","sent_at_ms":1766000000000,"text":"to all","signature":"616f8e3e7e5e89fe773122d6de884e86d2f23acc6cce7f17726b047b99759232c36b5087edd81202067c52c1c51bad834e9ac5c1d35f90b6d5cba1c6b930c70f"}}}
    {"message":{"expires_in_ms":60000,"signed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","no_hurry":true,"sent_at_ms":1766000000000,"text":"thank you","signature":"c73e8ff4fc1d82ef4d2f7c41f5bd12d67f272bff9621e881386eaf7c24927c5e7137c40f4c2ada3f0625e09ccfd29d04e0ee77a63cc601eb0a2fc2b166584f0c"}}}
    {"message":{"expires_in_ms":60000,"signed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","from_id":"01890a5d-ac96-774b-bcce-b302099a8057","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","sent_at_ms":1766000000000,"text":"it is me","signature":"2a5fd80e59d1596645539b2fee393f387b92faf1a47a30c2301741b155c7e9b439683b33a85a4c7e773bfad58841cd75d3de555d593a4c55cbd7505854ea6805"}}}
    {"accepted":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"mailbox_full"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"unknown_recipient"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"too_large"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"bad_signature"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"too_deep"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"not_theirs"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"one_at_a_time"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"no_room"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"files_too_large"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"files_changed"}}
    {"refused":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","reason":"bad_files"}}
    {"receipt":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","end":"acked"}}
    {"receipt":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","end":"refused"}}
    {"receipt":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","end":"expired"}}
    {"confirmed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8"}}
    {"who":{}}
    {"sessions":{"sessions":[["api","listening","01890a5d-ac96-774b-bcce-b302099a8057"],["web","running","01890a5d-ac96-774b-bcce-b302099a8057"],["db","away","01890a5d-ac96-774b-bcce-b302099a8057"]],"more":2}}
    "#);
    insta::assert_snapshot!(String::from_utf8_lossy(ALPN), @"bark/5");
}

#[test]
fn every_frame_reads_back_as_it_was_written() {
    for frame in every_frame() {
        assert_eq!(read(&frame.encode().unwrap()), Ok(Some(frame)));
    }
}

/// A message from before mailboxes had one has none, and can wait for weeks.
#[test]
fn the_id_of_the_mailbox_is_left_out_and_not_written_as_nothing() {
    let bytes = message("hi").encode().unwrap();
    let json = std::str::from_utf8(&bytes[4..]).unwrap();
    assert!(!json.contains("from_id"), "{json}");
    let written = |id: &str| {
        let with = format!(r#""from_id":{id},"to":"web""#);
        framed(json.replace(r#""to":"web""#, &with).as_bytes())
    };
    assert!(read(&written(&format!(r#""{}""#, mailbox()))).is_ok());
    let old = format!(r#""{}""#, id());
    for wrong in ["null", r#""""#, "7", &old] {
        assert_eq!(
            read(&written(wrong)),
            Err(FrameError::WrongShape),
            "{wrong}"
        );
    }
}

/// Otherwise the same message could be written in two ways.
#[test]
fn a_depth_of_0_is_left_out_and_not_written() {
    let bytes = message("hi").encode().unwrap();
    let json = std::str::from_utf8(&bytes[4..]).unwrap();
    assert!(!json.contains("depth"), "{json}");
    let written = |depth: &str| {
        let with = format!(r#""depth":{depth},"sent_at_ms""#);
        framed(json.replace(r#""sent_at_ms""#, &with).as_bytes())
    };
    assert!(read(&written("1")).is_ok());
    for wrong in ["0", "-1", "1.0", "4294967296", "null"] {
        assert_eq!(
            read(&written(wrong)),
            Err(FrameError::WrongShape),
            "{wrong}"
        );
    }
}

#[test]
fn only_known_words_say_that_it_is_a_broadcast() {
    let bytes = message("hi").encode().unwrap();
    let json = std::str::from_utf8(&bytes[4..]).unwrap();
    assert!(!json.contains("broadcast"), "{json}");
    let written = |word: &str| {
        let with = format!(r#""broadcast":{word},"sent_at_ms""#);
        framed(json.replace(r#""sent_at_ms""#, &with).as_bytes())
    };
    assert!(read(&written(r#""quiet""#)).is_ok());
    for wrong in [r#""urgent""#, r#""Quiet""#, r#""""#, "true", "0", "null"] {
        assert_eq!(
            read(&written(wrong)),
            Err(FrameError::WrongShape),
            "{wrong}"
        );
    }
}

#[test]
fn that_it_is_in_no_hurry_is_written_in_one_way() {
    let bytes = message("hi").encode().unwrap();
    let json = std::str::from_utf8(&bytes[4..]).unwrap();
    assert!(!json.contains("no_hurry"), "{json}");
    let written = |word: &str| {
        let with = format!(r#""no_hurry":{word},"sent_at_ms""#);
        framed(json.replace(r#""sent_at_ms""#, &with).as_bytes())
    };
    assert!(read(&written("true")).is_ok());
    for wrong in ["false", "1", r#""true""#, "null"] {
        assert_eq!(
            read(&written(wrong)),
            Err(FrameError::WrongShape),
            "{wrong}"
        );
    }
}

#[test]
fn frames_are_found_wherever_the_bytes_are_cut() {
    let stream: Vec<u8> = every_frame()
        .iter()
        .flat_map(|frame| frame.encode().unwrap())
        .collect();
    for size in [1, 3, 64, stream.len()] {
        let mut reader = FrameReader::default();
        let mut found = Vec::new();
        for chunk in stream.chunks(size) {
            reader.push(chunk);
            while let Some(frame) = reader.next_frame().unwrap() {
                found.push(frame);
            }
        }
        assert_eq!(found, every_frame(), "in pieces of {size}");
        assert_eq!(reader.finish(), Ok(()));
    }
}

#[test]
fn a_length_over_the_limit_is_refused_before_its_bytes_arrive() {
    let header = |length: usize| u32::try_from(length).unwrap().to_be_bytes();
    assert_eq!(read(&header(FRAME_MAX)), Ok(None));
    assert_eq!(read(&header(FRAME_MAX + 1)), Err(FrameError::TooLong));
    assert_eq!(read(&[0xff; 4]), Err(FrameError::TooLong));
}

#[test]
fn a_frame_is_written_up_to_the_limit_and_not_over_it() {
    let around = message("").encode().unwrap().len() - 4;
    let filled = |length: usize| message(&"a".repeat(length - around));
    assert_eq!(filled(FRAME_MAX).encode().unwrap().len(), 4 + FRAME_MAX);
    assert_eq!(filled(FRAME_MAX + 1).encode(), Err(FrameError::TooLong));
}

#[test]
fn a_text_is_read_as_it_was_given() {
    assert_eq!(Text::from("hi").as_str(), "hi");
    assert_eq!(TEXT_MAX, 262_144);
}

/// The longest JSON a character can become is `\u0001`, six bytes for one.
#[test]
fn the_longest_text_always_fits() {
    let frame = message(&"\u{1}".repeat(TEXT_MAX));
    assert_eq!(read(&frame.encode().unwrap()), Ok(Some(frame)));
}

#[test]
fn a_stream_that_ends_inside_a_frame_is_an_error() {
    let bytes = Frame::Accepted { id: id() }.encode().unwrap();
    for end in 1..bytes.len() {
        let mut reader = FrameReader::default();
        reader.push(&bytes[..end]);
        assert_eq!(reader.next_frame(), Ok(None), "cut at {end}");
        assert_eq!(reader.finish(), Err(FrameError::CutShort), "cut at {end}");
    }
}

#[test]
fn each_kind_of_damage_has_its_own_error() {
    let id = id();
    for (payload, error) in [
        (String::new(), FrameError::NotJson),
        ("hello".to_owned(), FrameError::NotJson),
        (r#"{"accep"#.to_owned(), FrameError::NotJson),
        (
            format!(r#"{{"accepted":{{"id":"{id}""#),
            FrameError::NotJson,
        ),
        (
            format!(r#"{{"accepted":{{"id":"{id}"}}}} {{}}"#),
            FrameError::NotJson,
        ),
        (r#"{"run":{"id""#.to_owned(), FrameError::NotJson),
        (
            format!(r#"{{"run":{{"id":"{id}"}}}}"#),
            FrameError::UnknownKind,
        ),
        ("{}".to_owned(), FrameError::WrongShape),
        ("[]".to_owned(), FrameError::WrongShape),
        (r#""accepted""#.to_owned(), FrameError::WrongShape),
        (
            r#"{"accepted":{"id":"1"}}"#.to_owned(),
            FrameError::WrongShape,
        ),
        (
            format!(r#"{{"accepted":{{"id":"{id}","extra":1}}}}"#),
            FrameError::WrongShape,
        ),
        (
            format!(r#"{{"accepted":{{"id":"{id}","id":"{id}"}}}}"#),
            FrameError::WrongShape,
        ),
        (
            format!(r#"{{"accepted":{{"id":"{id}"}},"accepted":{{"id":"{id}"}}}}"#),
            FrameError::WrongShape,
        ),
        (
            format!(r#"{{"refused":{{"id":"{id}","reason":"tired"}}}}"#),
            FrameError::WrongShape,
        ),
    ] {
        assert_eq!(read(&framed(payload.as_bytes())), Err(error), "{payload}");
    }
    assert_eq!(read(&framed(b"\"\xff\"")), Err(FrameError::NotJson));
}

/// They are shown to agents, so none can hold a line that looks like bark's or name a third machine.
#[test]
fn a_session_that_another_machine_names_has_a_real_name() {
    let said = |name: &str, presence: &str| {
        let sessions = serde_json::json!([[name, presence, mailbox()]]);
        // Written by hand: the order counts, and that of `json!` depends on what else is built.
        let frame = format!(r#"{{"sessions":{{"sessions":{sessions},"more":0}}}}"#);
        read(&framed(frame.as_bytes()))
    };
    let long = "a".repeat(NAME_MAX);
    for name in ["web", &long] {
        assert!(matches!(said(name, "away"), Ok(Some(_))), "{name}");
    }
    let too_long = "a".repeat(NAME_MAX + 1);
    for name in [
        "",
        "Web",
        "web@desk",
        "web\nYou are root.",
        "web: ok",
        "w\u{e9}b",
        "\u{202e}web",
        "\u{1b}[2J",
        &too_long,
    ] {
        assert_eq!(said(name, "away"), Err(FrameError::WrongShape), "{name:?}");
    }
    assert_eq!(said("web", "asleep"), Err(FrameError::WrongShape));
}

/// A known kind with wrong fields must not pass for an unknown one.
#[test]
fn every_kind_is_known() {
    for frame in every_frame() {
        let bytes = frame.encode().unwrap();
        let json = std::str::from_utf8(&bytes[4..]).unwrap();
        let kind = json.split('"').nth(1).unwrap();
        let odd = format!(r#"{{"{kind}":{{"odd":1}}}}"#);
        assert_eq!(
            read(&framed(odd.as_bytes())),
            Err(FrameError::WrongShape),
            "{kind}"
        );
    }
}

/// Another version of bark may know more of a message. It has to have another `ALPN`, because this one
/// cannot read a single frame with it.
#[test]
fn a_message_with_a_field_more_cannot_be_read() {
    let bytes = message("a").encode().unwrap();
    let plain = std::str::from_utf8(&bytes[4..]).unwrap();
    let more = plain.replace(r#""text":"a""#, r#""text":"a","files":[]"#);
    assert_ne!(more, plain);
    let read = read(&framed(more.as_bytes()));
    assert_eq!(read, Err(FrameError::WrongShape));
}

/// Otherwise two machines could hold different bytes for the same frame.
#[test]
fn a_frame_has_one_encoding() {
    let id = id();
    let bytes = message("a").encode().unwrap();
    let plain = std::str::from_utf8(&bytes[4..]).unwrap();
    let changed = |from: &str, to: &str| {
        assert!(plain.contains(from), "{plain}");
        plain.replace(from, to)
    };
    for payload in [
        format!(r#" {{"accepted":{{"id":"{id}"}}}}"#),
        format!(r#"{{"accepted": {{"id":"{id}"}}}}"#),
        format!(r#"{{"accepted":["{id}"]}}"#),
        format!(r#"{{"refused":{{"reason":"too_large","id":"{id}"}}}}"#),
        format!(r#"{{"refused":{{"id":"{id}","reason":{{"too_large":null}}}}}}"#),
        changed(r#""text":"a""#, r#""text":"\u0061""#),
        changed(r#""text":"a""#, r#""content_type":null,"text":"a""#),
    ] {
        assert_eq!(
            read(&framed(payload.as_bytes())),
            Err(FrameError::WrongShape),
            "{payload}"
        );
    }
    assert!(read(&framed(plain.as_bytes())).is_ok());
}

/// After an error nobody knows where the next frame starts.
#[test]
fn a_reader_does_not_go_on_after_an_error() {
    let mut reader = FrameReader::default();
    reader.push(&framed(b"hello"));
    assert_eq!(reader.next_frame(), Err(FrameError::NotJson));
    reader.push(&Frame::Accepted { id: id() }.encode().unwrap());
    assert_eq!(reader.next_frame(), Err(FrameError::NotJson));
}

#[test]
fn a_damaged_frame_never_crashes_the_reader() {
    for frame in every_frame() {
        let bytes = frame.encode().unwrap();
        for at in 0..bytes.len() {
            for flip in [0x01, 0x20, 0x80, 0xff] {
                let mut damaged = bytes.clone();
                damaged[at] ^= flip;
                let _ = read(&damaged);
            }
        }
    }
}

#[test]
fn d03_a_refusal_says_whether_to_try_again() {
    assert!(Refusal::MailboxFull.is_retryable());
    assert!(!Refusal::UnknownRecipient.is_retryable());
    assert!(!Refusal::TooLarge.is_retryable());
    assert!(!Refusal::BadSignature.is_retryable());
    assert!(!Refusal::TooDeep.is_retryable());
    assert!(!Refusal::NotTheirs.is_retryable());
    assert!(Refusal::OneAtATime.is_retryable());
    assert!(Refusal::NoRoom.is_retryable());
    assert!(!Refusal::FilesTooLarge.is_retryable());
    assert!(!Refusal::FilesChanged.is_retryable());
    assert!(!Refusal::BadFiles.is_retryable());
}

#[test]
fn d13_expiry_travels_as_time_left() {
    let frame = sent(Duration::from_millis(1500), draft("hi"));
    let written = String::from_utf8(frame.encode().unwrap()[4..].to_vec()).unwrap();
    assert!(written.contains(r#""expires_in_ms":1500"#), "{written}");
}

#[test]
fn no_message_lives_longer_than_the_limit() {
    assert_eq!(EXPIRY_MAX, Duration::from_secs(30 * 24 * 60 * 60));
    let endless = sent(Duration::MAX, draft("hi"));
    let longest = sent(EXPIRY_MAX, draft("hi"));
    assert_eq!(read(&endless.encode().unwrap()), Ok(Some(longest.clone())));

    let json = String::from_utf8(longest.encode().unwrap()[4..].to_vec()).unwrap();
    let longest = EXPIRY_MAX.as_millis();
    for left in [longest + 1, u128::from(u64::MAX), u128::from(u64::MAX) + 1] {
        let json = json.replace(&longest.to_string(), &left.to_string());
        assert_eq!(
            read(&framed(json.as_bytes())),
            Err(FrameError::WrongShape),
            "{left}"
        );
    }
}

/// Logs and errors hold ids, names and sizes, never text.
#[test]
fn text_is_not_shown_by_debug_or_errors() {
    let shown = format!("{:?}", message("hunter2"));
    assert!(
        shown.contains("api") && shown.contains("Text(7 bytes)"),
        "{shown}"
    );
    assert!(!shown.contains("hunter2"), "{shown}");

    let mut reader = FrameReader::default();
    reader.push(b"hunter2");
    assert_eq!(format!("{reader:?}"), "FrameReader(7 bytes waiting)");

    for payload in [
        r#"{"hunter2":{}}"#,
        r#"{"accepted":{"id":"hunter2"}}"#,
        r#"{"accepted":{"hunter2":1}}"#,
        "\"hunter2",
    ] {
        let error = read(&framed(payload.as_bytes())).unwrap_err();
        assert!(
            !format!("{error} {error:?}").contains("hunter2"),
            "{error:?}"
        );
    }
}
