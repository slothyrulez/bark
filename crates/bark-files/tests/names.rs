use bark_files::{DEPTH_MAX, FILE_NAME_MAX, FileName, FileNameError, PART_MAX};

fn refused(text: &str) -> FileNameError {
    text.parse::<FileName>().unwrap_err()
}

#[test]
fn an_ordinary_name_stays_as_it_is() {
    for text in [
        "a",
        "notes.txt",
        "src/main.rs",
        ".hidden",
        "a..b",
        "a b (1)",
        "España/año.txt",
        "日本/語",
        "-rf",
    ] {
        assert_eq!(text.parse::<FileName>().unwrap().as_str(), text);
    }
}

#[test]
fn no_name_leads_out_of_its_folder() {
    for text in [
        "..",
        "../a",
        "a/..",
        "a/../b",
        "a/../../b",
        ".",
        "./a",
        "a/.",
        "a/./b",
        "/a",
        "/",
        "//a",
        "/etc/passwd",
    ] {
        assert_eq!(refused(text), FileNameError::Leads, "{text}");
    }
}

#[test]
fn no_part_of_a_name_is_empty() {
    for text in ["", "a//b", "a/", "a/b//"] {
        assert_eq!(refused(text), FileNameError::Empty, "{text}");
    }
}

/// Line ends, codes for the terminal, and what turns the direction of writing: a name is shown to agents and
/// to people.
#[test]
fn a_name_holds_nothing_that_cannot_be_seen() {
    for c in [
        '\0',
        '\n',
        '\r',
        '\t',
        '\u{1b}',
        '\u{7f}',
        '\u{85}',
        '\u{9b}',
        '\u{200b}',
        '\u{200e}',
        '\u{202e}',
        '\u{2028}',
        '\u{2029}',
        '\u{2066}',
        '\u{feff}',
        '\u{fe0f}',
        '\u{e0041}',
        '\\',
    ] {
        for text in [format!("{c}"), format!("a{c}b"), format!("a/{c}/b")] {
            assert_eq!(refused(&text), FileNameError::Character, "{c:?}");
        }
    }
}

/// Which these are is tested where the list is.
#[test]
fn a_name_that_some_agents_cannot_read_is_none() {
    for text in ["a.", "a/b~1/c", "a /b", "a/x.con"] {
        assert_eq!(refused(text), FileNameError::HardToRead, "{text:?}");
    }
    assert!("x.con/y".parse::<FileName>().is_ok());
    // What nobody sees is still refused as that.
    assert_eq!(refused("a\u{200b}"), FileNameError::Character);
}

#[test]
fn a_name_has_an_end() {
    let part = "a".repeat(PART_MAX);
    assert!(part.parse::<FileName>().is_ok());
    assert_eq!(refused(&format!("{part}a")), FileNameError::TooLong);
    // Bytes count, not characters.
    assert_eq!(
        refused(&"ñ".repeat(PART_MAX / 2 + 1)),
        FileNameError::TooLong
    );

    let long = format!("{}/", "a".repeat(31)).repeat(31) + &"c".repeat(32);
    assert_eq!(long.len(), FILE_NAME_MAX);
    assert!(long.parse::<FileName>().is_ok());
    assert_eq!(refused(&format!("{long}c")), FileNameError::TooLong);
}

#[test]
fn a_name_is_not_in_what_is_printed_for_debugging() {
    let name: FileName = "secret/plan.txt".parse().unwrap();
    assert_eq!(format!("{name:?}"), "FileName(15 bytes)");
}

#[test]
fn a_name_is_not_deeper_than_it_can_be_deleted() {
    assert!(format!("{}a", "b/".repeat(63)).parse::<FileName>().is_ok());
    assert_eq!(
        refused(&format!("{}a", "b/".repeat(64))),
        FileNameError::TooDeep
    );
    assert_eq!(DEPTH_MAX, 64);
}
