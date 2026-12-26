use bark_proto::{AGENT_MAX, AgentName, Load, MachineName, NAME_MAX, NameError, SessionName};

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

/// The word of bark for an agent program, as in the name of its extension `bark-<agent>`. Nothing else has
/// this form, and it is short: a program is found by it.
#[test]
fn an_agent_has_a_short_name_of_small_letters_and_digits_in_parts() {
    let longest = "a".repeat(AGENT_MAX);
    for text in [
        "claude",
        "codex",
        "agy",
        "open-code",
        "a",
        "7",
        "a-1-b",
        &longest,
    ] {
        assert_eq!(text.parse::<AgentName>().unwrap().to_string(), text);
        assert_eq!(text.parse::<AgentName>().unwrap().as_str(), text);
    }
    let over = "a".repeat(AGENT_MAX + 1);
    for other in [
        "",
        "-",
        "-a",
        "a-",
        "a--b",
        "Claude",
        "claude code",
        "claude_code",
        "claude.code",
        "claude/code",
        "../claude",
        "claudé",
        "a\n",
        "a\0",
        &over,
    ] {
        assert!(other.parse::<AgentName>().is_err(), "{other:?}");
    }
    for c in char::MIN..=char::MAX {
        let plain = matches!(c, 'a'..='z' | '0'..='9');
        assert_eq!(c.to_string().parse::<AgentName>().is_ok(), plain, "{c:?}");
        let inside = format!("a{c}b").parse::<AgentName>();
        assert_eq!(inside.is_ok(), plain || c == '-', "{c:?} inside");
    }
}

/// Why it is none says nothing of the text: that may be a word of another program.
#[test]
fn the_error_of_an_agent_name_holds_none_of_it() {
    let error = "Zebra\u{1b}[2K".parse::<AgentName>().unwrap_err();
    assert_eq!(error.to_string(), "not the name of an agent program");
}

/// A later bark may give this word another form, or something that is no word. Then the mailbox is read
/// without it: all of `bark status` must not fail for one word.
#[test]
fn a_load_whose_agent_has_another_form_is_read_without_it() {
    let long = format!("\"{}\"", "a".repeat(33));
    for agent in [
        r#""Zed 9""#,
        r#""Codex""#,
        r#""""#,
        r#""-codex""#,
        long.as_str(),
        "7",
        "true",
        r#"{"word":"codex"}"#,
        r#"["codex"]"#,
        "null",
    ] {
        let line =
            format!(r#"{{"name":"api","unread":1,"waiting":2,"agent":{agent},"mailbox":7}}"#);
        let load: Load =
            serde_json::from_str(&line).unwrap_or_else(|error| panic!("{agent}: {error}"));
        assert_eq!(load.agent, None, "{agent}");
        assert_eq!(
            (load.name.to_string(), load.unread, load.waiting),
            ("api".into(), 1, 2)
        );
        assert_eq!(load.mailbox, Some(7), "{agent}");
    }
    let line = r#"{"name":"api","unread":1,"waiting":2,"agent":"zed-9"}"#;
    let load: Load = serde_json::from_str(line).unwrap();
    assert_eq!(load.agent.unwrap().as_str(), "zed-9");
}

/// A node tells which agent program the last session of a mailbox was, if that said so. In the form of
/// 0.2.0 there is no such word, in either direction.
#[test]
fn the_load_of_a_mailbox_names_its_agent_and_an_older_one_names_none() {
    let of_old = r#"{"name":"api","unread":1,"waiting":2,"mailbox":7,"conversation":"c"}"#;
    let old: Load = serde_json::from_str(of_old).unwrap();
    assert_eq!(old.agent, None);
    assert_eq!(serde_json::to_string(&old).unwrap(), of_old);

    let of_new =
        r#"{"name":"api","unread":1,"waiting":2,"mailbox":7,"conversation":"c","agent":"codex"}"#;
    let new: Load = serde_json::from_str(of_new).unwrap();
    assert_eq!(new.agent, Some("codex".parse().unwrap()));
    assert_eq!(serde_json::to_string(&new).unwrap(), of_new);

    // The other way: `Load` as 0.2.0 had it reads what a newer node says, and leaves the agent out.
    #[derive(serde::Deserialize)]
    struct LoadOf020 {
        name: SessionName,
        unread: usize,
        waiting: usize,
        #[serde(default)]
        mailbox: Option<i64>,
        #[serde(default)]
        conversation: Option<String>,
    }
    let read: LoadOf020 = serde_json::from_str(of_new).unwrap();
    let all = (read.name.as_str(), read.unread, read.waiting);
    assert_eq!(all, ("api", 1, 2));
    assert_eq!(
        (read.mailbox, read.conversation),
        (Some(7), Some("c".into()))
    );

    // One that is no name of ours is not read as one, and is not written on either.
    let other = of_new.replace("codex", "Codex CLI");
    let other: Load = serde_json::from_str(&other).unwrap();
    assert_eq!(other.agent, None);
    assert_eq!(serde_json::to_string(&other).unwrap(), of_old);
}
