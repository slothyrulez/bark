use std::time::Duration;

use bark_node::{Config, ConfigError};
use bark_store::Limits;

fn load(text: &str) -> Result<Config, ConfigError> {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    Config::load(&path)
}

fn is_default(config: &Config) {
    assert_eq!(config.message_ttl, Duration::from_secs(30 * 24 * 60 * 60));
    assert_eq!(config.message_max_bytes, 256 * 1024);
    assert_eq!(config.mailbox_max_messages.get(), 1000);
    assert_eq!(config.forward_hops_max, 8);
    assert_eq!(config.listen, None);
    assert_eq!(config.files_max_bytes, 1024 * 1024 * 1024);
    assert_eq!(config.files_from_a_machine, 4 * 1024 * 1024 * 1024);
    assert_eq!(config.files_leave_free, 2 * 1024 * 1024 * 1024);
    assert_eq!(config.files_kept, Duration::from_secs(7 * 24 * 60 * 60));
}

#[test]
fn without_a_file_or_without_keys_the_defaults_apply() {
    let folder = tempfile::tempdir().unwrap();
    is_default(&Config::load(&folder.path().join("config.toml")).unwrap());
    is_default(&load("").unwrap());
    is_default(&load("# nothing here\n").unwrap());
}

#[test]
fn every_key_is_read() {
    let config = load(
        r#"
        message_ttl = "12h"
        message_max_bytes = 1000
        mailbox_max_messages = 5
        forward_hops_max = 16
        files_max_bytes = 5000000000
        files_from_a_machine = 7000000000
        files_leave_free = 0
        files_kept = "1h"
        "#,
    )
    .unwrap();
    assert_eq!(config.message_ttl, Duration::from_secs(12 * 60 * 60));
    assert_eq!(config.message_max_bytes, 1000);
    assert_eq!(config.mailbox_max_messages.get(), 5);
    assert_eq!(config.forward_hops_max, 16);
    assert_eq!(config.files_max_bytes, 5_000_000_000);
    assert_eq!(config.files_from_a_machine, 7_000_000_000);
    assert_eq!(config.files_leave_free, 0);
    assert_eq!(config.files_kept, Duration::from_secs(60 * 60));
}

#[test]
fn it_listens_on_one_address_that_others_can_reach() {
    for (text, expected) in [
        ("192.168.1.5", "192.168.1.5:7710"),
        ("192.168.1.5:7000", "192.168.1.5:7000"),
        ("2001:db8::7", "[2001:db8::7]:7710"),
        ("[2001:db8::7]:7000", "[2001:db8::7]:7000"),
    ] {
        let config = load(&format!("listen = {text:?}")).unwrap();
        assert_eq!(config.listen, Some(expected.parse().unwrap()), "{text}");
    }
    for wrong in [
        "",
        "localhost",
        "0.0.0.0",
        "[::]:7000",
        "::ffff:0.0.0.0",
        "fe80::1",
        "fe80::1%eth0",
        "192.168.1.5:0",
        // Pairing needs the next one.
        "192.168.1.5:65535",
    ] {
        let error = load(&format!("listen = {wrong:?}"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("listen"), "{wrong}: {error}");
    }
}

#[test]
fn the_limits_of_the_mailboxes_come_from_the_configuration() {
    let limits = |text| load(text).unwrap().limits();
    let defaults = Limits {
        message_bytes: 256 * 1024,
        mailbox_messages: 1000,
    };
    assert_eq!(limits(""), defaults);
    let lower = Limits {
        message_bytes: 10,
        mailbox_messages: 3,
    };
    assert_eq!(
        limits("message_max_bytes = 10\nmailbox_max_messages = 3"),
        lower
    );
}

#[test]
fn a_duration_has_a_number_and_a_unit() {
    for (text, seconds) in [
        ("1s", 1),
        ("90s", 90),
        ("5m", 300),
        ("2h", 7200),
        ("30d", 2_592_000),
    ] {
        let config = load(&format!("message_ttl = \"{text}\"")).unwrap();
        assert_eq!(config.message_ttl, Duration::from_secs(seconds), "{text}");
    }
}

#[test]
fn a_wrong_key_or_value_is_named() {
    for (key, value) in [
        ("mesage_ttl", r#""12h""#),
        // It does nothing yet, and whoever sets it must not think that it does.
        ("known_addresses_only", "false"),
        ("message_ttl", r#""31d""#),
        ("message_ttl", r#""2592001s""#),
        ("message_ttl", r#""0s""#),
        ("message_ttl", r#""12""#),
        ("message_ttl", r#""d""#),
        ("message_ttl", r#""""#),
        ("message_ttl", r#""-1d""#),
        ("message_ttl", r#""+1d""#),
        ("message_ttl", r#""1é""#),
        ("message_ttl", r#""18446744073709551615d""#),
        ("message_ttl", "60"),
        ("message_max_bytes", "0"),
        ("message_max_bytes", "262145"),
        ("message_max_bytes", "-1"),
        ("mailbox_max_messages", "0"),
        ("forward_hops_max", "0"),
        ("forward_hops_max", "17"),
        ("forward_hops_max", "-1"),
        ("files_max_bytes", "0"),
        ("files_max_bytes", "-1"),
        ("files_leave_free", "-1"),
        ("files_from_a_machine", "-1"),
        // The store forgets a message then.
        ("files_kept", r#""31d""#),
        ("files_kept", r#""0s""#),
    ] {
        let error = load(&format!("{key} = {value}")).unwrap_err().to_string();
        assert!(error.contains("config.toml"), "{error}");
        assert!(error.contains(key), "{key} = {value} gave: {error}");
    }
}

/// Otherwise a typo in the file would quietly open or close something.
#[test]
fn a_link_to_nowhere_is_not_a_missing_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("config.toml");
    std::os::unix::fs::symlink("nowhere", &path).unwrap();
    assert!(matches!(Config::load(&path), Err(ConfigError::Read { .. })));
}

#[test]
fn a_file_that_cannot_be_used_is_an_error() {
    assert!(matches!(
        load("message_ttl ="),
        Err(ConfigError::Wrong { .. })
    ));
    let folder = tempfile::tempdir().unwrap();
    assert!(matches!(
        Config::load(folder.path()),
        Err(ConfigError::Read { .. })
    ));
}
