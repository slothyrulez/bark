//! How a text that somebody else wrote is shown among the words of bark.

use std::path::Path;

use bark_client::shown::{command, from_home, json, moved_in, path, said, visible};

#[test]
fn a_text_that_a_terminal_shows_as_it_is_stays_as_it_is() {
    for plain in [
        "",
        "bark hook wait",
        "/home/u/.local/bin/bark",
        "echo \"$HOME\" 'it' ~ {a,b} | sh; #!",
        // No other sign had to be written out, so nobody has to tell this one from a written one.
        r"C:\Users\u",
    ] {
        assert_eq!(visible(plain, false), plain);
        assert_eq!(visible(plain, true), plain);
    }
}

#[test]
fn what_starts_a_line_moves_the_cursor_or_hides_is_written_out() {
    for (text, seen) in [
        ("a\nb", r"a\nb"),
        ("a\r\nb\tc", r"a\r\nb\tc"),
        ("\u{1b}[2J", r"\u{1b}[2J"),
        ("a\u{7}\u{0}\u{7f}", r"a\u{7}\u{0}\u{7f}"),
        // Other ways to end a line, and signs that turn the text around or show as nothing.
        ("a\u{85}\u{2028}\u{2029}b", r"a\u{85}\u{2028}\u{2029}b"),
        ("a\u{202e}b\u{200b}\u{feff}", r"a\u{202e}b\u{200b}\u{feff}"),
        ("a\u{a0}b", r"a\u{a0}b"),
        // Then the backslash too, so that a text cannot say `\n` itself and pass for a written one.
        ("a\\n\n", r"a\\n\n"),
    ] {
        assert_eq!(visible(text, false), seen, "{text:?}");
        assert_eq!(visible(text, true), seen, "{text:?}");
    }
}

/// Somebody must know a path again, so its letters stay. In a name or a line of a program they could look like
/// other letters, and there nothing is lost when they are written out.
#[test]
fn letters_of_other_alphabets_stay_only_where_they_are_asked_for() {
    assert_eq!(visible("añil/日本", true), "añil/日本");
    assert_eq!(visible("añil/日本", false), r"a\u{f1}il/\u{65e5}\u{672c}");
    // Not a sign that sits on the letter before it, nor a letter that shows as nothing.
    for unseen in ['\u{301}', '\u{20d0}', '\u{3164}', '\u{115f}', '\u{fe20}'] {
        let text = format!("a{unseen}b");
        let seen = format!("a{}b", unseen.escape_default());
        assert_eq!(visible(&text, true), seen);
    }
    // Nor what is no letter.
    assert_eq!(visible("a→b😀", true), r"a\u{2192}b\u{1f600}");
}

#[test]
fn it_is_said_as_one_word_and_only_its_start() {
    assert_eq!(
        said("/usr/bin/bark-0.2+x=y_z", false),
        "/usr/bin/bark-0.2+x=y_z"
    );
    assert_eq!(said("", false), "''");
    assert_eq!(said("bark hook wait", false), "'bark hook wait'");
    assert_eq!(said("it's", false), r"'it'\''s'");
    assert_eq!(said("a\nb", false), r"'a\nb'");
    assert_eq!(said("añil", true), "'añil'");
    // A shell makes a folder of it.
    assert_eq!(said("~/bin/bark", true), "'~/bin/bark'");
    assert_eq!(said("añil", false), r"'a\u{f1}il'");
    assert_eq!(said(&"x".repeat(300), false), "x".repeat(300));
    assert_eq!(
        said(&"x".repeat(301), false),
        format!("{}… (cut)", "x".repeat(300))
    );
    // Characters, not bytes, and counted before anything is written out.
    let long = "ñ\n".repeat(151);
    let cut = format!("'{}'… (cut)", r"ñ\n".repeat(150));
    assert_eq!(said(&long, true), cut);
}

#[test]
fn a_path_keeps_its_letters_and_an_ordinary_one_has_no_quotes() {
    assert_eq!(
        path(Path::new("/home/u/.claude/settings.json")),
        "/home/u/.claude/settings.json"
    );
    assert_eq!(path(Path::new("/home/u/my files")), "'/home/u/my files'");
    assert_eq!(path(Path::new("/home/añil")), "'/home/añil'");
    assert_eq!(
        path(Path::new("/home/a\nbark: b\u{1b}[2J")),
        r"'/home/a\nbark: b\u{1b}[2J'"
    );
    // Never cut: its end names the file, and two files in one long folder would read the same.
    let long = format!("/{}/settings.json", "x".repeat(400));
    assert_eq!(path(Path::new(&long)), long);
}

#[test]
fn a_folder_in_the_home_of_the_user_is_shown_from_there() {
    let shown = |folder: &str, home: &str| from_home(folder, Some(Path::new(home)));
    assert_eq!(shown("/home/u/src/api", "/home/u"), "~/src/api");
    assert_eq!(shown("/home/u", "/home/u/"), "~");
    assert_eq!(shown("/home/user/api", "/home/u"), "/home/user/api");
    // A shell finds it with these quotes, and not with others.
    assert_eq!(shown("/home/u/my api", "/home/u"), "~/'my api'");
    assert_eq!(shown("/home/u/a\nb", "/home/u"), r"~/'a\nb'");
    // `~` would say nothing there, and nobody lives in a home that is not set.
    for home in ["/", "", "u"] {
        assert_eq!(shown("/srv/api", home), "/srv/api", "{home:?}");
    }
    assert_eq!(from_home("/srv/api", None), "/srv/api");
}

#[test]
fn a_command_is_shown_word_by_word_and_whole() {
    assert_eq!(
        command(&["mcp", "add", "bark", "--", "/x/bark", "mcp"]),
        "mcp add bark -- /x/bark mcp"
    );
    let args = [
        "add".to_owned(),
        String::new(),
        "my bark".into(),
        "a\nb".into(),
    ];
    assert_eq!(command(&args), r"add '' 'my bark' 'a\nb'");
    // It is bark's own, so nothing of it is cut.
    let long = "x".repeat(400);
    assert_eq!(command(&[&long]), long);
    // A path may be among the words, so its letters stay.
    assert_eq!(
        command(&["add", "/home/añil/bark"]),
        "add '/home/añil/bark'"
    );
}

/// After a sentence of bark that leads it in. Moved in, it stands apart from the lines of bark.
#[test]
fn what_a_program_printed_is_moved_in_line_by_line() {
    assert_eq!(moved_in(""), "");
    assert_eq!(moved_in(" \n\n"), "");
    assert_eq!(moved_in("one"), "\n    one");
    assert_eq!(
        moved_in("\n  one\r\n\nbark: two\u{1b}[2J\n\ta\u{f1}il\n\n"),
        "\n    one\n\n    bark: two\\u{1b}[2J\n    \\ta\\u{f1}il"
    );
    assert_eq!(
        moved_in(&"x".repeat(301)),
        format!("\n    {}… (cut)", "x".repeat(300))
    );
    let twenty = "line\n".repeat(20);
    assert_eq!(moved_in(&twenty), "\n    line".repeat(20));
    let more = "line\n".repeat(22);
    let cut = format!("{}\n    … (2 more lines)", "\n    line".repeat(20));
    assert_eq!(moved_in(&more), cut);
    let one = "line\n".repeat(21);
    let cut = format!("{}\n    … (1 more lines)", "\n    line".repeat(20));
    assert_eq!(moved_in(&one), cut);
}

/// `serde_json` writes out only the signs below the space. A terminal hides, or follows, some more.
#[test]
fn json_is_shown_with_every_sign_that_would_not_show_written_as_json_writes_it() {
    let value = serde_json::json!({
        "command": "/a\u{9b}2J\u{85}b\u{2028}c\u{202e}d\u{200b}e\u{a0}/añil 日本/😀 \"x\" \\ \n",
        "ñ": [1, true, null],
    });
    let pretty = format!("{value:#}");
    let shown = json(&pretty);
    let expected = r#"{
  "command": "/a\u009b2J\u0085b\u2028c\u202ed\u200be\u00a0/añil 日本/\ud83d\ude00 \"x\" \\ \n",
  "ñ": [
    1,
    true,
    null
  ]
}"#;
    assert_eq!(shown, expected);
    // The same JSON to whoever reads it.
    let read: serde_json::Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(read, value);
    // And nothing to do where nothing hides.
    assert_eq!(json(r#"{"a": "b c"}"#), r#"{"a": "b c"}"#);
}
