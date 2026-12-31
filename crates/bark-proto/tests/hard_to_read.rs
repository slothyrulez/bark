use bark_proto::is_hard_to_read;

/// Each of these was tried with Claude Code: it asks its user about the file, whatever the user has allowed, or says that
/// there is none.
#[test]
fn a_path_that_some_agents_cannot_read_is_known() {
    for part in [
        "a.",
        "a..",
        "...",
        "x.con.",
        "a ",
        "a\t",
        "a\n",
        "a\u{b}",
        "a\u{a0}",
        "a\u{2003}",
        "a\u{3000}",
        "a\u{feff}",
        "notes~1.bak",
        "a~12.txt",
        "~1",
        "ab~x~2",
        "PROGRA~1",
    ] {
        for path in [part.to_owned(), format!("{part}/b"), format!("b/{part}")] {
            assert!(is_hard_to_read(&path), "{path:?}");
        }
    }
    for path in [
        "x.con", "x.CoN", "x.nul", "x.prn", "x.aux", "x.com1", "b/x.COM9", "a.lpt1", "x.y.lpt9",
    ] {
        assert!(is_hard_to_read(path), "{path:?}");
    }
}

/// These it reads.
#[test]
fn a_path_that_only_looks_like_one_is_not() {
    for path in [
        "con",
        "nul",
        "NUL",
        "com1",
        "con.txt",
        "a.con.txt",
        "nul/x",
        "x.con/y",
        "x.com0",
        "x.com10",
        "x.conin$",
        "x.icon",
        "x.com",
        "x.lpt",
        "a~",
        "~a",
        "a~b",
        "a~x1",
        "a~/1",
        "1~",
        "a~\u{0661}",
        "a...b",
        ".a",
        "a:b",
        " a",
        "a b",
        "a/ b",
        "\u{a0}a",
        "a\u{200b}",
        "",
    ] {
        assert!(!is_hard_to_read(path), "{path:?}");
    }
}
