//! What counts as the version of a program, and what an extension says for `--version`.

use bark_client::{CONTRACT, EXTENSION, VERSION, is_version};

#[test]
fn a_version_is_two_or_three_short_numbers_and_perhaps_a_word_before_a_release() {
    for version in [
        "0.2.0",
        "2.1.358",
        "1.2",
        "12345.12345.12345",
        "0.3.0-rc.1",
        "0.3.0-rc1",
        "0.181.0-alpha.3",
        "1.0-beta",
        "1.0.0-abcdefghijklmnopqrst",
        "1.0.0-nightly.12345",
    ] {
        assert!(is_version(version), "{version}");
    }
    for other in [
        "",
        "1",
        "1.",
        ".1",
        "1..3",
        "1.2.3.4",
        // The address of a machine, alone or where a word belongs.
        "192.0.2.77",
        "1.2-192.0.2.77",
        "1.2-rc.192.0.2.77",
        "1.2-rc.1.2",
        "123456.1",
        "1.123456",
        "v1.2.3",
        "1.2.3 ",
        "1.2.3-",
        "1.2.3-.1",
        "1.2.3-1",
        "1.2.3-rc.",
        "1.2.3-rc..1",
        "1.2.3-rc.123456",
        "1.2.3-RC.1",
        "1.2.3-rc-1",
        "1.2.3-rc.1x",
        "1.2.3-abcdefghijklmnopqrstu",
        "1.2.3-abcdefghijklmnop.12345",
        "1.2.3+4",
        "1.2.3\n",
        "１.２",
    ] {
        assert!(!is_version(other), "{other:?}");
    }
}

/// Many programs print their name and a number for `--version`. The second line is what only an extension of
/// bark says, and its number is that of what bark and an extension expect of each other.
#[test]
fn an_extension_says_its_version_and_then_that_it_is_one() {
    assert_eq!(CONTRACT, 1);
    assert_eq!(*EXTENSION, format!("{}\nbark extension 1", *VERSION));
    assert!(!VERSION.contains('\n'));
}
