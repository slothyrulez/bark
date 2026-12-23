use bark_proto::{MachineName, NAME_MAX, NameError, SessionName};

#[test]
fn names_print_back_as_they_were_written() {
    for text in ["a", "7", "api", "api-2", "web_shop", "v0.1-beta"] {
        assert_eq!(text.parse::<SessionName>().unwrap().to_string(), text);
        assert_eq!(text.parse::<MachineName>().unwrap().to_string(), text);
    }
}

#[test]
fn a_name_is_refused_when_empty_or_too_long() {
    let longest = "a".repeat(NAME_MAX);
    assert_eq!(longest.parse::<SessionName>().unwrap().as_str(), longest);

    assert_eq!("".parse::<SessionName>(), Err(NameError::Empty));
    let over = "a".repeat(NAME_MAX + 1);
    assert_eq!(over.parse::<SessionName>(), Err(NameError::TooLong));
    assert_eq!(over.parse::<MachineName>(), Err(NameError::TooLong));
}

/// Every character there is: control, invisible and look-alike ones are refused with all the rest.
#[test]
fn only_plain_lowercase_characters_are_allowed() {
    for c in char::MIN..=char::MAX {
        let plain = matches!(c, 'a'..='z' | '0'..='9');
        let inside = plain || matches!(c, '-' | '_' | '.');

        let first = c.to_string().parse::<SessionName>();
        assert_eq!(first.is_ok(), plain, "{c:?} as the first character");
        let second = format!("a{c}").parse::<SessionName>();
        assert_eq!(second.is_ok(), inside, "{c:?} inside a name");
        if !inside {
            assert_eq!(second, Err(NameError::Character(c)));
        }
    }
}

#[test]
fn a_name_starts_with_a_letter_or_digit() {
    for text in ["-rf", ".hidden", "_x"] {
        let start = text.chars().next().unwrap();
        assert_eq!(text.parse::<SessionName>(), Err(NameError::Start(start)));
    }
}

/// Errors end up in front of agents and in logs, so a character that could hide or mislead there is
/// spelled out.
#[test]
fn errors_hold_plain_characters_only() {
    let low = char::MIN..'\u{3200}';
    let high = ('\u{3200}'..=char::MAX).step_by(101);
    for c in low.chain(high) {
        for text in [c.to_string(), format!("a{c}")] {
            if let Err(error) = text.parse::<SessionName>() {
                let message = error.to_string();
                assert!(
                    message.chars().all(|c| c == ' ' || c.is_ascii_graphic()),
                    "{message:?}"
                );
            }
        }
    }
    let message = |text: &str| text.parse::<SessionName>().unwrap_err().to_string();
    assert!(message("a\u{200b}").ends_with("not U+200B"));
    assert!(message("a b").ends_with("not U+0020"));
    assert!(message("a/b").ends_with("not '/'"));
}

#[test]
fn a_bad_character_is_reported_before_the_length() {
    let long = format!("a{}", "\u{e9}".repeat(NAME_MAX));
    assert_eq!(
        long.parse::<SessionName>(),
        Err(NameError::Character('\u{e9}'))
    );
}

#[test]
fn a_name_that_others_could_take_for_somebody_else_is_known() {
    let passes = |name: &str| name.parse::<SessionName>().unwrap().passes_for_another();
    for name in [
        "user",
        "human",
        "system",
        "assistant",
        "claude",
        "claude-code",
        "anthropic",
        "bark",
        "user.",
        "user_-",
        "claude_code",
        "claude.code",
    ] {
        assert!(passes(name), "{name}");
    }
    for name in ["user-api", "users", "web-shop", "web"] {
        assert!(!passes(name), "{name}");
    }
}
