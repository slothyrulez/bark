//! The code that `bark invite` prints and `bark join` reads.

use std::collections::HashSet;
use std::net::SocketAddr;

use bark_link::{Code, LinkKey, LinkSecret};

fn key() -> LinkKey {
    LinkSecret::from_bytes(&[1; 32]).key()
}

fn code(at: &str) -> Code {
    Code::new(at.parse().unwrap(), key())
}

#[test]
fn it_says_where_the_machine_is_and_who() {
    for at in ["192.0.2.7:4501", "[2001:db8::7]:4501"] {
        let code = code(at);
        let read: Code = code.to_string().parse().unwrap();
        assert_eq!(read.address(), at.parse::<SocketAddr>().unwrap());
        assert_eq!(read.key(), key());
        assert_eq!(read.secret().as_bytes(), code.secret().as_bytes());
    }
}

#[test]
fn it_is_one_word_that_a_double_click_selects_from_its_start() {
    let text = code("192.0.2.7:4501").to_string();
    assert!(text.starts_with("bark1_"), "{text}");
    let is_allowed = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
    assert!(text.chars().all(is_allowed), "{text}");
}

/// `bark` tells a code from a name by it: a name has at most 64 characters.
#[test]
fn every_one_has_94_characters() {
    for at in [
        "192.0.2.7:1",
        "192.0.2.7:65535",
        "[2001:db8::7]:4501",
        "[::1]:1",
    ] {
        assert_eq!(code(at).to_string().len(), 94, "{at}");
    }
}

#[test]
fn no_two_are_the_same() {
    let codes: HashSet<_> = (0..100)
        .map(|_| code("192.0.2.7:4501").to_string())
        .collect();
    assert_eq!(codes.len(), 100);
}

#[test]
fn a_part_of_one_is_not_a_code() {
    let text = code("192.0.2.7:4501").to_string();
    for end in 0..text.len() {
        assert!(text[..end].parse::<Code>().is_err(), "{end}");
    }
    for more in [
        format!("{text}A"),
        format!("{text}AAAA"),
        format!(" {text}"),
    ] {
        assert!(more.parse::<Code>().is_err(), "{more}");
    }
    let other = text.replacen("bark1", "bark2", 1);
    assert!(other.parse::<Code>().is_err(), "{other}");
}

/// Nobody can be reached there from another machine.
#[test]
fn an_address_that_holds_only_here_is_not_in_a_code() {
    for at in [
        "0.0.0.0:4501",
        "[::]:4501",
        "[::ffff:0.0.0.0]:4501",
        "[fe80::7]:4501",
        "192.0.2.7:0",
    ] {
        let text = code(at).to_string();
        assert!(text.parse::<Code>().is_err(), "{at}");
    }
}

#[test]
fn debug_does_not_show_the_secret() {
    let code = code("192.0.2.7:4501");
    let shown = format!("{code:?}");
    assert!(shown.contains("192.0.2.7:4501"), "{shown}");
    assert!(shown.contains(&key().to_string()), "{shown}");
    assert!(shown.ends_with("hidden)"), "{shown}");
}
