use std::time::Duration;

use bark_proto::{
    Broadcast, DEPTH_MAX, Draft, Frame, FrameError, FrameReader, HOPS_MAX, MachineKey,
    MachineKeyError, MailboxId, Message, MessageId, SentFile, SigningKey, Text, Unverified,
};

fn nook() -> SigningKey {
    SigningKey::from_bytes(&[1; 32])
}

fn attic() -> SigningKey {
    SigningKey::from_bytes(&[2; 32])
}

fn id() -> MessageId {
    "67e55044-10b1-426f-9247-bb680e5fe0c8".parse().unwrap()
}

fn draft() -> Draft {
    Draft {
        id: id(),
        from: "api".parse().unwrap(),
        from_id: None,
        to: "web".parse().unwrap(),
        to_machine: attic().machine_key(),
        in_reply_to: Some("f47ac10b-58cc-4372-a567-0e02b2c3d479".parse().unwrap()),
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 1_766_000_000_000,
        content_type: Some("text/plain".parse().unwrap()),
        text: Text::from("the tests pass"),
    }
}

fn mailbox() -> MailboxId {
    "01890a5d-ac96-774b-bcce-b302099a8057".parse().unwrap()
}

fn signed() -> Message {
    nook().sign(draft()).into_message()
}

#[test]
fn a_signed_message_is_verified_and_names_its_author() {
    let verified = signed().verify().unwrap();
    assert_eq!(verified.message(), &signed());
    assert_eq!(verified.message().from_machine, nook().machine_key());
    assert_eq!(verified.message().text.as_str(), "the tests pass");
}

type Change = fn(&mut Message, MessageId);

/// Every field, one test each in effect: a new field must be added here and to the signature.
#[test]
fn changing_any_field_breaks_the_signature() {
    let other: MessageId = "f47ac10b-58cc-4372-a567-0e02b2c3d479".parse().unwrap();
    let Message {
        id: _,
        from: _,
        from_machine: _,
        from_id: _,
        to: _,
        to_machine: _,
        in_reply_to: _,
        depth: _,
        broadcast: _,
        no_hurry: _,
        sent_at_ms: _,
        content_type: _,
        text: _,
        files: _, // They have tests of their own.
        signature: _,
        forward: _,
    } = signed();
    let changes: [(&str, Change); 16] = [
        ("id", |m, other| m.id = other),
        ("from", |m, _| m.from = "root".parse().unwrap()),
        ("from_machine", |m, _| {
            m.from_machine = attic().machine_key()
        }),
        ("from_id", |m, _| m.from_id = Some(mailbox())),
        ("to", |m, _| m.to = "db".parse().unwrap()),
        ("to_machine", |m, _| m.to_machine = nook().machine_key()),
        ("in_reply_to", |m, _| m.in_reply_to = Some(id())),
        ("no in_reply_to", |m, _| m.in_reply_to = None),
        ("depth", |m, _| m.depth = 1),
        ("broadcast", |m, _| m.broadcast = Some(Broadcast::Quiet)),
        ("no_hurry", |m, _| m.no_hurry = true),
        ("sent_at_ms", |m, _| m.sent_at_ms += 1),
        ("content_type", |m, _| {
            m.content_type = Some("text/html".parse().unwrap())
        }),
        ("no content_type", |m, _| m.content_type = None),
        ("text", |m, _| m.text = Text::from("the tests fail")),
        ("signature", |m, _| {
            m.signature = attic().sign(draft()).into_message().signature
        }),
    ];
    for (field, change) in changes {
        let mut message = signed();
        change(&mut message, other);
        assert_eq!(message.verify(), Err(Unverified::BadSignature), "{field}");
    }
}

#[test]
fn the_depth_of_a_reply_is_signed() {
    for depth in [1, 2, 256, u32::MAX] {
        let deep = Draft { depth, ..draft() };
        let deep = nook().sign(deep).into_message();
        assert_eq!(deep.depth, depth);
        assert!(deep.clone().verify().is_ok());
        for other in [0, depth - 1, depth ^ 0x0100_0000] {
            let changed = Message {
                depth: other,
                ..deep.clone()
            };
            assert_eq!(
                changed.verify(),
                Err(Unverified::BadSignature),
                "{depth} as {other}"
            );
        }
    }
}

#[test]
fn that_it_is_a_broadcast_is_signed_too() {
    for depth in [0, 1, u32::MAX] {
        let quiet = Draft {
            depth,
            broadcast: Some(Broadcast::Quiet),
            ..draft()
        };
        let quiet = nook().sign(quiet).into_message();
        assert_eq!(quiet.broadcast, Some(Broadcast::Quiet));
        assert!(quiet.clone().verify().is_ok());
        // Not even with a depth that has the same bytes as the word.
        for depth in [depth, 0, 1, u32::from_be_bytes(*b"quie")] {
            let changed = Message {
                broadcast: None,
                depth,
                ..quiet.clone()
            };
            assert_eq!(changed.verify(), Err(Unverified::BadSignature), "{depth}");
        }
    }
}

#[test]
fn a_quiet_broadcast_wakes_nobody() {
    for depth in [0, 21] {
        let quiet = Draft {
            depth,
            broadcast: Some(Broadcast::Quiet),
            ..draft()
        };
        assert!(!nook().sign(quiet).message().wakes());
    }
}

/// With every other field that is only there when it is needed, and without.
#[test]
fn that_it_is_in_no_hurry_is_signed_too() {
    for depth in [0, 1, u32::MAX] {
        for broadcast in [None, Some(Broadcast::Quiet)] {
            let calm = Draft {
                depth,
                broadcast,
                no_hurry: true,
                ..draft()
            };
            let (original, _) = forwarded();
            for calm in [
                nook().sign(calm.clone()),
                attic().forward(calm, original.clone()),
            ] {
                let calm = calm.into_message();
                assert!(calm.no_hurry);
                assert!(calm.clone().verify().is_ok());
                let changed = Message {
                    no_hurry: false,
                    ..calm
                };
                assert_eq!(changed.verify(), Err(Unverified::BadSignature));
            }
        }
    }
}

/// With every other field that is only there when it is needed, and without.
#[test]
fn the_id_of_the_mailbox_is_signed_too() {
    let other = "01890a5d-ac96-774b-bcce-b302099a8058".parse().unwrap();
    for depth in [0, 1, u32::MAX] {
        for broadcast in [None, Some(Broadcast::Quiet)] {
            for no_hurry in [false, true] {
                let known = Draft {
                    from_id: Some(mailbox()),
                    depth,
                    broadcast,
                    no_hurry,
                    ..draft()
                };
                let file = SentFile {
                    name: "plan".into(),
                    bytes: 4,
                    hash: [7; 32].into(),
                };
                for known in [
                    nook().sign(known.clone()),
                    nook().sign_with_files(known.clone(), vec![file]),
                    attic().forward(known, forwarded().0),
                ] {
                    let known = known.into_message();
                    assert_eq!(known.from_id, Some(mailbox()));
                    assert!(known.clone().verify().is_ok());
                    for from_id in [None, Some(other)] {
                        let changed = Message {
                            from_id,
                            ..known.clone()
                        };
                        assert_eq!(changed.verify(), Err(Unverified::BadSignature));
                    }
                }
            }
        }
    }
}

/// The last two that are only there when they are needed stand next to each other.
#[test]
fn an_id_is_not_taken_for_files() {
    let known = Draft {
        from_id: Some(mailbox()),
        ..draft()
    };
    let known = nook().sign(known).into_message();
    let file = SentFile {
        name: mailbox().to_string(),
        bytes: 0,
        hash: [0; 32].into(),
    };
    let changed = Message {
        from_id: None,
        files: vec![file],
        ..known
    };
    assert_eq!(changed.verify(), Err(Unverified::BadSignature));
}

/// What was written before mailboxes had an id is passed on as it was signed.
#[test]
fn a_mailbox_with_an_id_passes_on_a_message_from_one_without() {
    let (original, _) = forwarded();
    assert_eq!(original.from_id, None);
    let draft = Draft {
        from_id: Some(mailbox()),
        ..written(&attic(), "web", ("db", &third()), "see what api says")
    };
    let forward = attic().forward(draft, original.clone());
    let verified = forward.into_message().verify().unwrap();
    assert_eq!(verified.message().forward.as_deref(), Some(&original));
}

#[test]
fn a_message_in_no_hurry_wakes_nobody_and_an_answer_to_it_does() {
    let wakes = |no_hurry, depth| {
        let draft = Draft {
            no_hurry,
            depth,
            ..draft()
        };
        nook().sign(draft).message().wakes()
    };
    assert!(!wakes(true, 0) && !wakes(true, 1));
    assert!(wakes(false, 1));
}

/// Written before messages had a depth. Databases hold such messages.
#[test]
fn a_message_from_before_there_was_a_depth_is_still_verified() {
    let old = r#"{"message":{"expires_in_ms":60000,"signed":{"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","from":"api","from_machine":"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c","to":"web","to_machine":"8139770ea87d175f56a35466c34c7ecccb8d8a91b4ee37a25df60f5b8fc9b394","in_reply_to":"f47ac10b-58cc-4372-a567-0e02b2c3d479","sent_at_ms":1766000000000,"content_type":"application/json","text":"{\"ok\": true}","signature":"65bda82aa281929173da794c7157d53372c1ed2b8796fc6ed44f339151c89e138df935798dd3f7d69656d53896e402ea7b4a056b36b21ca9c0315d5fee11ec06"}}}"#;
    let mut reader = FrameReader::default();
    reader.push(&(old.len() as u32).to_be_bytes());
    reader.push(old.as_bytes());
    let Ok(Some(Frame::Message { signed, .. })) = reader.next_frame() else {
        panic!("it is not read");
    };
    assert_eq!(signed.depth, 0);
    assert!(signed.verify().is_ok());
}

#[test]
fn the_deepest_reply_that_wakes_is_known() {
    let wakes = |depth| nook().sign(Draft { depth, ..draft() }).message().wakes();
    assert_eq!(DEPTH_MAX, 20);
    assert!(wakes(0) && wakes(20));
    assert!(!wakes(21) && !wakes(u32::MAX));
}

#[test]
fn changing_any_byte_of_the_text_breaks_the_signature() {
    let text = signed().text.as_str().to_owned();
    for at in 0..text.len() {
        let mut bytes = text.clone().into_bytes();
        bytes[at] ^= 1;
        let message = Message {
            text: Text::from(String::from_utf8(bytes).unwrap()),
            ..signed()
        };
        assert_eq!(message.verify(), Err(Unverified::BadSignature), "byte {at}");
    }
}

/// The content type and the text are signed next to each other. Without a length before each, these
/// two messages would be signed as the same bytes.
#[test]
fn text_cannot_move_from_one_field_to_the_next() {
    let split = |content_type: &str, text: &str| Draft {
        content_type: Some(content_type.parse().unwrap()),
        text: Text::from(text),
        ..draft()
    };
    let one = nook().sign(split("text/plain", "er text")).into_message();
    let other = nook().sign(split("text/plainer", " text")).into_message();
    let moved = Message {
        signature: one.signature,
        ..other
    };
    assert_eq!(moved.verify(), Err(Unverified::BadSignature));
}

/// Made outside our code: `R` is the identity point and `s` is `k * a`. Ed25519's usual check
/// accepts it, the strict one does not.
#[test]
fn a_signature_that_only_the_loose_check_accepts_is_refused() {
    let signature = concat!(
        "0100000000000000000000000000000000000000000000000000000000000000",
        "e7f2f40eb2b0deb49d7b39e08f3c07898ed8c5d896072876d35afd1789c6b400",
    );
    let bytes = data_encoding::HEXLOWER
        .decode(signature.as_bytes())
        .unwrap();
    let loose = ed25519_dalek::Signature::from_slice(&bytes).unwrap();
    let key = ed25519_dalek::SigningKey::from_bytes(&[1; 32]).verifying_key();
    ed25519_dalek::Verifier::verify(&key, &signed().signed_bytes(), &loose).unwrap();

    let message = Message {
        signature: signature.parse().unwrap(),
        ..signed()
    };
    assert_eq!(message.verify(), Err(Unverified::BadSignature));
}

/// The bytes that are signed are part of the protocol: a change here needs a new version in the
/// label and in `ALPN`. Ed25519 always gives the same signature for the same key and bytes.
#[test]
fn the_signed_form_is_known() {
    insta::assert_snapshot!(nook().machine_key(), @"8a88e3dd7409f195fd52db2d3cba5d72ca6709bf1d94121bf3748801b40f6f5c");
    insta::assert_snapshot!(signed().signature, @"6b1ffd707a9142ab1feb7565dd8adac8599f30c14696a5ca4a09e8eb4f94947b5a40d990529a0201f19e7e079c74c2e040d4860c139379a3ccd236b5551d5906");
}

/// The same bytes without our label are a signature made for something else.
#[test]
fn a_signature_made_for_something_else_is_refused() {
    use ed25519_dalek::Signer;
    let message = signed();
    let key = ed25519_dalek::SigningKey::from_bytes(&[1; 32]);
    let labelled = message.signed_bytes();
    assert!(labelled.starts_with(b"bark message 1\0"));
    let signature = |bytes: &[u8]| key.sign(bytes).to_bytes().into();
    assert!(
        Message {
            signature: signature(&labelled),
            ..message.clone()
        }
        .verify()
        .is_ok()
    );
    let mut newer = labelled.clone();
    newer[b"bark message ".len()] = b'2';
    let newer = Message {
        signature: signature(&newer),
        ..message.clone()
    };
    assert_eq!(newer.verify(), Err(Unverified::BadSignature));
    let bare = &labelled[b"bark message 1\0".len()..];
    assert_eq!(
        Message {
            signature: signature(bare),
            ..message
        }
        .verify(),
        Err(Unverified::BadSignature)
    );
}

#[test]
fn a_machine_key_has_one_spelling() {
    let key = nook().machine_key();
    let text = key.to_string();
    assert_eq!(text.len(), 64);
    assert_eq!(text.parse(), Ok(key));
    for other in [
        text.to_uppercase(),
        text[1..].to_owned(),
        format!("{text}00"),
        format!("{text} "),
        String::new(),
    ] {
        assert_eq!(
            other.parse::<MachineKey>(),
            Err(MachineKeyError),
            "{other:?}"
        );
    }
}

/// A point's height is a number below `2^255 - 19`. A few small ones can also be written with that
/// added, which would give one machine two keys.
#[test]
fn a_key_written_as_a_larger_number_is_refused() {
    let three = format!("03{}", "00".repeat(31));
    assert!(three.parse::<MachineKey>().is_ok());
    let three_again = format!("f0{}7f", "ff".repeat(30));
    assert_eq!(three_again.parse::<MachineKey>(), Err(MachineKeyError));
}

/// With such a key, one signature can fit many messages.
#[test]
fn weak_machine_keys_are_refused() {
    let identity_point = format!("01{}", "00".repeat(31));
    assert_eq!(identity_point.parse::<MachineKey>(), Err(MachineKeyError));
}

#[test]
fn a_signing_key_is_kept_and_read_back_but_never_shown() {
    let key = SigningKey::generate();
    assert_ne!(key.machine_key(), SigningKey::generate().machine_key());
    assert_eq!(
        SigningKey::from_bytes(&key.to_bytes()).machine_key(),
        key.machine_key()
    );
    assert_eq!(format!("{:?}", nook()), "SigningKey(hidden)");
}

#[test]
fn public_keys_and_signatures_are_shown_whole() {
    let Message {
        from_machine,
        signature,
        ..
    } = signed();
    assert_eq!(
        format!("{from_machine:?}"),
        format!("MachineKey({from_machine})")
    );
    assert_eq!(format!("{signature:?}"), format!("Signature({signature})"));
}

/// There is no unsigned mode.
#[test]
fn a_message_without_a_signature_is_not_read() {
    let bytes = Frame::Message {
        expires_in: Duration::from_secs(60),
        signed: signed().into(),
    }
    .encode()
    .unwrap();
    let json = std::str::from_utf8(&bytes[4..]).unwrap();
    let signature = signed().signature.to_string();
    for (from, to) in [
        (format!(r#","signature":"{signature}""#), ""),
        (format!(r#""{signature}""#), "null"),
        (signature.clone(), ""),
        (signature.clone(), &signature[2..]),
        (signature.clone(), &signature.to_uppercase()),
    ] {
        assert!(json.contains(&from));
        let json = json.replace(&from, to);
        let mut reader = FrameReader::default();
        reader.push(&(json.len() as u32).to_be_bytes());
        reader.push(json.as_bytes());
        assert_eq!(reader.next_frame(), Err(FrameError::WrongShape), "{json}");
    }
}

fn third() -> SigningKey {
    SigningKey::from_bytes(&[3; 32])
}

/// From `from` on `by`'s machine to `to` on `to`'s machine.
fn written(by: &SigningKey, from: &str, to: (&str, &SigningKey), text: &str) -> Draft {
    Draft {
        id: MessageId::random(),
        from: from.parse().unwrap(),
        from_id: None,
        to: to.0.parse().unwrap(),
        to_machine: to.1.machine_key(),
        in_reply_to: None,
        depth: 0,
        broadcast: None,
        no_hurry: false,
        sent_at_ms: 1_766_000_000_000 + u64::from(by.machine_key().as_bytes()[0]),
        content_type: None,
        text: Text::from(text),
    }
}

/// api on nook writes to web on attic, which passes it on to db on the third machine.
fn forwarded() -> (Message, Message) {
    let original = nook()
        .sign(written(&nook(), "api", ("web", &attic()), "the tests pass"))
        .into_message();
    let draft = written(&attic(), "web", ("db", &third()), "see what api says");
    let forward = attic().forward(draft, original.clone()).into_message();
    (original, forward)
}

#[test]
fn a_forward_holds_the_original_unchanged_with_its_signature() {
    let (original, forward) = forwarded();
    let verified = forward.clone().verify().unwrap();
    assert_eq!(verified.message().forward.as_deref(), Some(&original));
    assert_eq!(forward.from_machine, attic().machine_key());
    assert_eq!(forward.text.as_str(), "see what api says");
    assert_eq!((original.hops(), forward.hops()), (0, 1));
}

type Changed = dyn Fn(&mut Message);

#[test]
fn what_a_forward_holds_is_signed() {
    let (original, forward) = forwarded();
    let other = nook()
        .sign(written(&nook(), "api", ("web", &attic()), "the tests fail"))
        .into_message();
    let changes: [(&str, Box<Changed>); 4] = [
        ("removed", Box::new(|m| m.forward = None)),
        (
            "another",
            Box::new(move |m| m.forward = Some(Box::new(other.clone()))),
        ),
        (
            "its text",
            Box::new(|m| m.forward.as_mut().unwrap().text = Text::from("the tests fail")),
        ),
        (
            "added",
            Box::new(move |m| {
                *m = attic()
                    .sign(written(
                        &attic(),
                        "web",
                        ("db", &third()),
                        "see what api says",
                    ))
                    .into_message();
                m.forward = Some(Box::new(original.clone()));
            }),
        ),
    ];
    for (change, how) in changes {
        let mut changed = forward.clone();
        how(&mut changed);
        assert_eq!(changed.verify(), Err(Unverified::BadSignature), "{change}");
    }
}

/// The forwarder signs again what it was given, which is still checked against its author.
#[test]
fn a_forward_of_a_message_with_a_wrong_signature_is_refused() {
    let (mut original, _) = forwarded();
    original.text = Text::from("the tests fail");
    let draft = written(&attic(), "web", ("db", &third()), "see what api says");
    let forward = attic().forward(draft, original).into_message();
    assert_eq!(forward.verify(), Err(Unverified::BadSignature));
}

/// Only what was written to its machine can be passed on: a machine that got hold of another's
/// message cannot pass it on as if it had received it.
#[test]
fn only_the_machine_that_a_message_was_written_to_can_pass_it_on() {
    let original = nook()
        .sign(written(&nook(), "api", ("web", &attic()), "the tests pass"))
        .into_message();
    let draft = written(&third(), "web", ("ops", &nook()), "see what api says");
    let forward = third().forward(draft, original.clone()).into_message();
    assert_eq!(forward.verify(), Err(Unverified::NotTheirs));
}

/// Session names are the claim of their machine, and a renamed mailbox keeps what was written to its
/// old name. So another session of that machine may pass it on.
#[test]
fn another_session_of_that_machine_may_pass_it_on() {
    let original = nook()
        .sign(written(&nook(), "api", ("web", &attic()), "the tests pass"))
        .into_message();
    let draft = written(&attic(), "front", ("ops", &nook()), "see what api says");
    let forward = attic().forward(draft, original).into_message();
    assert!(forward.verify().is_ok());
}

/// A wrong signature anywhere in the chain counts as one, however deep.
#[test]
fn a_wrong_signature_deep_in_a_chain_is_found() {
    let (mut original, _) = forwarded();
    original.text = Text::from("the tests fail");
    let draft = written(&attic(), "web", ("db", &third()), "see what api says");
    let forward = attic().forward(draft, original).into_message();
    let draft = written(&third(), "db", ("api", &nook()), "and this came to me");
    let again = third().forward(draft, forward).into_message();
    assert_eq!(again.verify(), Err(Unverified::BadSignature));
}

/// Each hop nests the one before it, so the reader sees each one who passed it on.
#[test]
fn a_forward_of_a_forward_keeps_the_whole_chain() {
    let (original, forward) = forwarded();
    let draft = written(&third(), "db", ("api", &nook()), "and this came to me");
    let again = third().forward(draft, forward.clone()).into_message();
    assert_eq!(again.hops(), 2);
    let verified = again.verify().unwrap();
    let held = verified.message().forward.as_deref().unwrap();
    assert_eq!(held, &forward);
    assert_eq!(held.forward.as_deref(), Some(&original));
}

/// Every machine stops at the same depth, whatever its setting: a deeper chain is not even checked.
#[test]
fn a_chain_deeper_than_any_setting_is_refused() {
    assert_eq!(HOPS_MAX, 16);
    let (keys, names) = ([nook(), attic()], ["api", "web"]);
    let mut message = nook()
        .sign(written(&nook(), "api", ("web", &attic()), "0"))
        .into_message();
    for hop in 1..=HOPS_MAX + 1 {
        let (by, to) = (hop % 2, (hop + 1) % 2);
        let draft = written(
            &keys[by],
            names[by],
            (names[to], &keys[to]),
            &hop.to_string(),
        );
        message = keys[by].forward(draft, message).into_message();
        assert_eq!(message.hops(), hop);
        let expected = if hop <= HOPS_MAX {
            Ok(())
        } else {
            Err(Unverified::TooDeep)
        };
        assert_eq!(message.clone().verify().map(drop), expected, "{hop}");
    }
}

#[test]
fn a_forward_travels_and_reads_back_as_it_was_written() {
    let (_, forward) = forwarded();
    let frame = Frame::Message {
        expires_in: Duration::from_secs(60),
        signed: Box::new(forward),
    };
    let mut reader = FrameReader::default();
    reader.push(&frame.encode().unwrap());
    assert_eq!(reader.next_frame(), Ok(Some(frame)));
}

/// Limits count the text of every message in the chain, or one could hold many times what they allow.
#[test]
fn the_bytes_of_a_message_are_those_of_its_whole_chain() {
    let (original, forward) = forwarded();
    assert_eq!(original.bytes(), "the tests pass".len());
    assert_eq!(
        forward.bytes(),
        "see what api says".len() + "the tests pass".len()
    );
}
