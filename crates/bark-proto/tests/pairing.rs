//! What two machines tell each other while they pair.

use bark_proto::{
    BadSignature, Introduction, PAIRING_MAX, PairingError, PairingRequest, PairingSecret,
    SigningKey,
};

/// The link keys of the two machines.
const NOOK: &[u8; 32] = &[7; 32];
const ATTIC: &[u8; 32] = &[8; 32];

fn nook() -> SigningKey {
    SigningKey::from_bytes(&[1; 32])
}

fn introduction() -> Introduction {
    nook().introduce(NOOK, ATTIC, "192.0.2.7:4500".parse().unwrap())
}

fn request() -> PairingRequest {
    PairingRequest {
        secret: PairingSecret::from_bytes([9; 16]),
        from: introduction(),
    }
}

fn json() -> String {
    String::from_utf8(request().encode().to_vec()).unwrap()
}

#[test]
fn an_introduction_holds_between_the_two_machines_that_it_names() {
    assert_eq!(introduction().verify(NOOK, ATTIC), Ok(()));
    assert_eq!(introduction().machine, nook().machine_key());
}

/// Otherwise a machine could pass on what another one said about itself, as its own.
#[test]
fn it_holds_for_no_other_machine_and_not_the_other_way_round() {
    let other = &[6; 32];
    for (from, to) in [(other, ATTIC), (NOOK, other), (ATTIC, NOOK)] {
        assert_eq!(introduction().verify(from, to), Err(BadSignature));
    }
}

#[test]
fn changing_any_field_breaks_the_signature() {
    let Introduction {
        machine: _,
        address: _,
        signature: _,
    } = introduction();
    let mut changed = introduction();
    changed.machine = SigningKey::from_bytes(&[2; 32]).machine_key();
    assert_eq!(changed.verify(NOOK, ATTIC), Err(BadSignature));
    for address in ["192.0.2.8:4500", "192.0.2.7:4501"] {
        let mut changed = introduction();
        changed.address = address.parse().unwrap();
        assert_eq!(changed.verify(NOOK, ATTIC), Err(BadSignature));
    }
    let mut changed = introduction();
    changed.signature = [0; 64].into();
    assert_eq!(changed.verify(NOOK, ATTIC), Err(BadSignature));
}

/// The other machine may have another version of bark, so what is signed never changes by accident.
#[test]
fn what_is_signed_stays_the_same() {
    insta::assert_snapshot!(introduction().signature);
}

#[test]
fn both_arrive_as_they_were_sent() {
    let read = Introduction::decode(&introduction().encode()).unwrap();
    assert_eq!(read, introduction());
    insta::assert_snapshot!(json());
    let read = PairingRequest::decode(json().as_bytes()).unwrap();
    assert_eq!(read.secret.as_bytes(), &[9; 16]);
    assert_eq!(read.from, introduction());
}

#[test]
fn there_is_one_way_to_write_it() {
    let json = json();
    let spelled_otherwise = [
        json.replace(':', ": "),
        json.replacen('{', r#"{"more":1,"#, 1),
        json.replace("0909", "090"),
        json.replace("192.0.2.7:4500", "[::ffff:192.0.2.7]:4500"),
        format!("{json} "),
        json[1..].into(),
        String::new(),
    ];
    for json in spelled_otherwise {
        assert_eq!(
            PairingRequest::decode(json.as_bytes()).err(),
            Some(PairingError),
            "{json}"
        );
    }
}

#[test]
fn the_longest_ones_fit() {
    let address = "[2001:db8:1111:2222:3333:4444:5555:6666]:65535"
        .parse()
        .unwrap();
    let from = nook().introduce(NOOK, ATTIC, address);
    let request = PairingRequest { from, ..request() };
    assert!(request.encode().len() <= PAIRING_MAX);
}

#[test]
fn debug_does_not_show_the_secret() {
    let shown = format!("{:?}", request());
    assert!(shown.contains("192.0.2.7:4500"), "{shown}");
    assert!(shown.contains("PairingSecret(hidden)"), "{shown}");
    assert!(!shown.contains("0909"), "{shown}");
}

#[test]
fn no_two_secrets_are_the_same() {
    let (one, other) = (PairingSecret::generate(), PairingSecret::generate());
    assert_ne!(one.as_bytes(), other.as_bytes());
}
