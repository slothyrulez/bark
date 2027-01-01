//! What a message says of the files that go with it.

use std::time::Duration;

use bark_proto::{
    Draft, FileHash, FileHashError, Frame, FrameReader, Message, SentFile, SigningKey, Text,
    Unverified,
};

fn nook() -> SigningKey {
    SigningKey::from_bytes(&[1; 32])
}

fn draft() -> Draft {
    Draft {
        id: "67e55044-10b1-426f-9247-bb680e5fe0c8".parse().unwrap(),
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
        text: Text::from("the plan"),
    }
}

fn file(name: &str, bytes: u64, hash: u8) -> SentFile {
    SentFile {
        name: name.to_owned(),
        bytes,
        hash: FileHash::from([hash; 32]),
    }
}

fn files() -> Vec<SentFile> {
    vec![file("docs/plan.md", 4, 7), file("b", 0, 8)]
}

fn signed() -> Message {
    nook().sign_with_files(draft(), files()).into_message()
}

type Change = fn(&mut Vec<SentFile>);

#[test]
fn everything_that_is_said_of_a_file_is_signed() {
    assert_eq!(signed().files, files());
    assert!(signed().verify().is_ok());
    let changes: [(&str, Change); 9] = [
        ("name", |files| files[0].name.push('x')),
        ("size", |files| files[1].bytes = 1),
        ("hash", |files| files[1].hash = FileHash::from([9; 32])),
        ("order", |files| files.reverse()),
        ("one less", |files| drop(files.pop())),
        ("one more", |files| files.push(file("c", 0, 8))),
        ("one twice", |files| files.push(files[1].clone())),
        ("none", Vec::clear),
        // The same bytes one after the other, but not the same names.
        ("moved", |files| {
            let last = files[0].name.pop().unwrap();
            files[1].name.insert(0, last);
        }),
    ];
    for (what, change) in changes {
        let mut message = signed();
        change(&mut message.files);
        assert_eq!(message.verify(), Err(Unverified::BadSignature), "{what}");
    }
}

#[test]
fn no_hurry_and_files_are_not_taken_for_each_other() {
    for no_hurry in [false, true] {
        let draft = Draft {
            no_hurry,
            ..draft()
        };
        let mut message = nook().sign_with_files(draft, files()).into_message();
        assert!(message.clone().verify().is_ok());
        message.no_hurry = !no_hurry;
        assert_eq!(message.verify(), Err(Unverified::BadSignature));
    }
}

/// Machines signed messages before there were files.
#[test]
fn a_message_without_files_is_what_it_always_was() {
    let without = nook().sign_with_files(draft(), Vec::new());
    assert_eq!(without, nook().sign(draft()));
    let json = serde_json::to_string(without.message()).unwrap();
    assert!(!json.contains("files"), "{json}");
}

/// Each hop has its own.
#[test]
fn the_files_of_a_message_that_is_passed_on_are_signed_too() {
    let attic = SigningKey::from_bytes(&[2; 32]);
    let mut message = attic.forward(draft(), signed()).into_message();
    assert!(message.clone().verify().is_ok());
    message.forward.as_mut().unwrap().files[0].bytes = 5;
    assert_eq!(message.verify(), Err(Unverified::BadSignature));
}

#[test]
fn files_travel_with_the_message() {
    let frame = Frame::Message {
        expires_in: Duration::from_secs(60),
        signed: signed().into(),
    };
    let bytes = frame.encode().unwrap();
    let json = std::str::from_utf8(&bytes[4..]).unwrap();
    let hash = "08".repeat(32);
    let one = format!(r#"{{"name":"b","bytes":0,"hash":"{hash}"}}"#);
    assert!(json.contains(&one), "{json}");
    let mut reader = FrameReader::default();
    reader.push(&bytes);
    assert_eq!(reader.next_frame().unwrap(), Some(frame));
}

/// Whoever takes it says what is wrong with a name. A frame that nobody can read says nothing, and comes again.
#[test]
fn a_name_that_nobody_would_take_can_still_be_read() {
    for name in ["../x", "/etc/passwd", "", "a\nb"] {
        let sent = nook().sign_with_files(draft(), vec![file(name, 0, 0)]);
        let json = serde_json::to_string(sent.message()).unwrap();
        let read: Message = serde_json::from_str(&json).unwrap();
        assert_eq!(read.verify().unwrap(), sent);
    }
}

#[test]
fn no_name_is_in_what_is_printed_for_debugging() {
    let printed = format!("{:?}", signed());
    assert!(!printed.contains("plan"), "{printed}");
    assert!(printed.contains("12 bytes"), "{printed}");
    let hash = FileHash::from([0xab; 32]);
    assert_eq!(format!("{hash:?}"), format!("FileHash({hash})"));
}

#[test]
fn a_hash_has_one_spelling() {
    let hash = FileHash::from([0xab; 32]);
    let text = hash.to_string();
    assert_eq!(text, "ab".repeat(32));
    assert_eq!(text.parse(), Ok(hash));
    assert_eq!(hash.as_bytes(), &[0xab; 32]);
    for other in [
        text.to_uppercase(),
        text[1..].to_owned(),
        format!("{text}00"),
        format!("{text} "),
        "g".repeat(64),
        "é".repeat(32),
        String::new(),
    ] {
        assert_eq!(other.parse::<FileHash>(), Err(FileHashError), "{other:?}");
    }
}
