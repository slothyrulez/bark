//! The rule that lets the sessions of an agent program read the files that other agents sent.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use bark_client::received::{Form, Found, Goes, ReadRule, Reads, Refused, meets};
use serde_json::{Map, Value, json};
use tempfile::TempDir;

fn about(rule: &str, folder: &Path, ignores_case: bool) -> bool {
    let begins = match rule {
        "may-read" => Some("/"),
        _ => rule
            .strip_prefix("may-read ")
            .and_then(|it| it.strip_suffix(" all")),
    };
    begins.is_some_and(|begins| meets(Path::new(begins), folder, ignores_case))
}

static FORM: Form = Form {
    agent: "Zebra",
    around: ("may-read ", " all"),
    escaped: &['*', '['],
    cannot: |path| path.contains('?').then_some("a `?` in it"),
    about: |rule, folder| about(rule, folder, false),
};
static ANY_CASE: Form = Form {
    about: |rule, folder| about(rule, folder, true),
    ..FORM
};

fn rule(data: &str) -> ReadRule {
    ReadRule::for_data(&FORM, Path::new(data))
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(object) => object,
        other => panic!("{other}"),
    }
}

const OURS: &str = "may-read /no/bark/files all";

#[test]
fn it_is_about_the_folder_of_received_files_and_never_about_the_data_folder() {
    assert_eq!(rule("/no/bark").text(), OURS);
    let entry = json!({"permissions": {"allow": [OURS]}});
    let plan = rule("/no/bark").plan(Path::new("/etc/settings.json"));
    let start = format!("The rule, in /etc/settings.json:\n\n{entry:#}\n\nIt lets sessions read");
    assert!(plan.starts_with(&start), "{plan}");
}

#[test]
fn a_letter_that_stands_for_more_gets_a_backslash() {
    let its = rule("/no/a*b[c] (d)");
    assert_eq!(its.text(), r"may-read /no/a\*b\[c] (d)/files all");
}

#[test]
fn for_a_path_that_no_rule_can_name_there_is_none_and_it_says_why() {
    let its = rule("/no/a?b");
    assert!(its.is_refused());
    // bark never wrote such a line, so one that is there is somebody else's. It is named, and stays.
    let theirs = object(json!({"permissions": {"allow": ["may-read /no/a?b/files all"]}}));
    let mut settings = theirs.clone();
    let found = its.look(&settings);
    assert!(!found.is_there);
    assert_eq!(found.others, ["may-read /no/a?b/files all"]);
    assert!(!its.put(&mut settings) && !its.take(&mut settings));
    assert_eq!(settings, theirs);
    assert_eq!(
        its.look(&Map::new()).notes(Path::new("/etc/settings.json")),
        "bark adds no rule for the files that other agents send: '/no/a?b/files' has a `?` in it, which no rule of Zebra can name. \
        A session may stop and ask you before it reads a file that another agent sent.\n"
    );
}

/// `inbox` names the real path, and Claude Code goes by that.
#[test]
fn it_names_the_real_place_of_a_folder_behind_a_link_also_before_the_folder_is_there() {
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("disk")).unwrap();
    symlink(root.join("disk"), root.join("share")).unwrap();
    let text = || {
        let its = ReadRule::for_data(&FORM, &root.join("share/bark"));
        its.text().to_owned()
    };
    let real = format!("may-read {}/disk/bark/files all", root.display());
    assert_eq!(text(), real);
    fs::create_dir_all(root.join("disk/bark/files")).unwrap();
    assert_eq!(text(), real);
}

/// Else a second one would go in once the folder is there, and nobody would know the first one again.
#[test]
fn it_is_the_same_before_and_after_the_folder_is_there_however_its_path_is_written() {
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    let plain = format!("may-read {}/new/bark/files all", root.display());
    let paths = ["new//bark", "new/./bark/", "new/x/../bark", "new/bark"];
    let texts = || {
        paths.map(|path| {
            rule(&format!("{}/{path}", root.display()))
                .text()
                .to_owned()
        })
    };
    // Except behind a `..` that nobody can follow yet.
    let mut before = [(); 4].map(|()| plain.clone());
    before[2].clear();
    assert_eq!(texts(), before);
    fs::create_dir_all(root.join("new/bark/files")).unwrap();
    fs::create_dir(root.join("new/x")).unwrap();
    assert_eq!(texts(), [(); 4].map(|()| plain.clone()));
}

/// The system goes through a link before it goes up from there. By the text alone it would be the rule for another folder.
#[test]
fn a_path_that_nobody_can_follow_yet_gets_no_rule() {
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("t/deep")).unwrap();
    symlink(root.join("t/deep"), root.join("link")).unwrap();
    symlink(root.join("later"), root.join("nowhere")).unwrap();
    for (data, missing, then) in [
        ("new/../link/../y", "new", "t/y"),
        ("nowhere/bark", "later", "later/bark"),
    ] {
        let data = root.join(data);
        let its = ReadRule::for_data(&FORM, &data);
        assert!(its.is_refused() && its.text().is_empty());
        let notes = its.look(&Map::new()).notes(Path::new("/etc/settings.json"));
        let why = format!(
            "bark adds no rule for the files that other agents send: {} leads through something that is not there yet",
            data.display()
        );
        assert!(notes.starts_with(&why), "{notes}");
        fs::create_dir(root.join(missing)).unwrap();
        let text = format!("may-read {}/files all", root.join(then).display());
        assert_eq!(ReadRule::for_data(&FORM, &data).text(), text);
    }
}

/// A link may lead to the database, to the keys, which lie in the folder of the configuration, or to a folder above them.
#[test]
fn only_a_folder_of_barks_own_gets_a_rule_and_never_a_link() {
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    let data = root.join("bark");
    let files = data.join("files");
    for folder in ["bark", "config/bark", "disk"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    let text = format!("may-read {} all", files.display());
    let refuses = |what: &str| {
        let its = ReadRule::for_data(&FORM, &data);
        assert!(its.is_refused(), "{what}");
        // One from before is found all the same, and goes.
        assert_eq!(its.text(), text);
        let mut settings = object(json!({"permissions": {"allow": ["x", text]}}));
        let found = its.look(&settings);
        assert!(found.is_there);
        let notes = found.notes(Path::new("/etc/settings.json"));
        assert!(notes.contains(what), "{notes}");
        assert_eq!(Reads::of_found(&found, || true), Reads::HasToGo);
        assert!(its.put(&mut settings));
        assert_eq!(
            Value::Object(settings.clone()),
            json!({"permissions": {"allow": ["x"]}})
        );
        assert!(!its.put(&mut settings));
    };
    for to in [
        "/".into(),
        root.clone(),
        data.clone(),
        root.join("config"),
        root.join("config/bark"),
        root.join("disk"),
        root.join("nowhere"),
    ] {
        symlink(&to, &files).unwrap();
        refuses("is a link, which may lead anywhere");
        fs::remove_file(&files).unwrap();
    }
    fs::write(&files, "").unwrap();
    refuses("is not a folder");
    fs::remove_file(&files).unwrap();
    for is_there in [false, true] {
        if is_there {
            fs::create_dir(&files).unwrap();
        }
        let its = ReadRule::for_data(&FORM, &data);
        assert!(!its.is_refused());
        assert_eq!(its.text(), text);
    }
}

#[test]
fn it_goes_to_the_end_of_what_is_allowed_and_leaves_the_rest_as_it_is() {
    let its = rule("/no/bark");
    for (was, then) in [
        (json!({}), json!({"permissions": {"allow": [OURS]}})),
        (
            json!({"permissions": {}}),
            json!({"permissions": {"allow": [OURS]}}),
        ),
        (
            json!({"z": 1, "permissions": {"deny": ["x"], "allow": ["b", "a"]}, "a": 2}),
            json!({"z": 1, "permissions": {"deny": ["x"], "allow": ["b", "a", OURS]}, "a": 2}),
        ),
    ] {
        let mut settings = object(was);
        assert!(its.put(&mut settings));
        assert_eq!(Value::Object(settings.clone()), then);
        assert!(!its.put(&mut settings));
        assert_eq!(Value::Object(settings), then);
    }
}

#[test]
fn it_is_taken_out_with_what_is_empty_then_and_nothing_else_goes() {
    let its = rule("/no/bark");
    for (was, then) in [
        (json!({"permissions": {"allow": [OURS]}}), json!({})),
        (
            json!({"permissions": {"allow": [OURS], "deny": []}}),
            json!({"permissions": {"deny": []}}),
        ),
        (
            json!({"permissions": {"allow": ["b", OURS, "a", OURS]}}),
            json!({"permissions": {"allow": ["b", "a"]}}),
        ),
        // Whatever else is odd there, a rule of bark's goes when bark goes.
        (
            json!({"permissions": {"allow": [7, OURS], "deny": "x", "ask": [["y"]]}}),
            json!({"permissions": {"allow": [7], "deny": "x", "ask": [["y"]]}}),
        ),
    ] {
        let mut settings = object(was);
        assert!(its.take(&mut settings));
        assert_eq!(Value::Object(settings), then);
    }
    // What was empty before bark, and what is not to the letter.
    for stays in [
        json!({"permissions": {"allow": []}}),
        json!({"permissions": {}}),
        json!({"permissions": {"allow": ["may-read /no/bark/files  all", "may-read /no/bark all"]}}),
        json!({"permissions": {"deny": [OURS]}}),
        json!({"permissions": 7}),
        json!({"permissions": {"allow": OURS}}),
    ] {
        let mut settings = object(stays.clone());
        assert!(!its.take(&mut settings), "{stays}");
        assert_eq!(Value::Object(settings), stays);
    }
}

/// Also where the crate is built alone, without the feature that keeps the order.
#[test]
fn the_other_keys_keep_their_order() {
    let mut settings = Map::new();
    for key in ["z", "permissions", "m", "a"] {
        settings.insert(key.into(), json!(1));
    }
    let order = |all: &Map<String, Value>| -> Vec<String> {
        let keys = all.keys().filter(|key| *key != "permissions");
        keys.cloned().collect()
    };
    let before = order(&settings);
    settings["permissions"] = json!({"allow": [OURS]});
    assert!(rule("/no/bark").take(&mut settings));
    assert_eq!(order(&settings), before);
}

#[test]
fn permissions_in_another_form_are_left_alone() {
    let its = rule("/no/bark");
    for odd in [
        json!({"permissions": 7}),
        json!({"permissions": null}),
        json!({"permissions": []}),
        json!({"permissions": {"allow": "x"}}),
        json!({"permissions": {"allow": {}}}),
    ] {
        let mut settings = object(odd.clone());
        let found = its.look(&settings);
        assert_eq!(found.refused, Some(Refused::Odd), "{odd}");
        assert_eq!(found.word(), "not understood");
        assert_eq!(
            found.notes(Path::new("/etc/settings.json")),
            "bark adds no rule for the files that other agents send: the `permissions` in /etc/settings.json are not an object in \
            which `allow` is a list. A session may stop and ask you before it reads a file that another agent sent.\n"
        );
        assert!(!its.put(&mut settings));
        assert_eq!(Value::Object(settings), odd);
    }
}

fn found(form: &'static Form, permissions: Value) -> Found {
    let its = ReadRule::for_data(form, Path::new("/no/bark"));
    its.look(&object(json!({ "permissions": permissions })))
}

#[test]
fn a_rule_of_somebody_else_that_goes_before_it_is_seen() {
    for (rule, is_about_it) in [
        ("may-read", true),
        ("may-read / all", true),
        ("may-read /no all", true),
        ("may-read /no/bark/files all", true),
        ("may-read /no/bark/files/one all", true),
        ("may-read /no/bar all", false),
        ("may-read /no/bark/files-old all", false),
        ("may-read /NO all", false),
        ("may-write /no all", false),
    ] {
        for key in ["deny", "ask"] {
            let its = found(&FORM, json!({"allow": [OURS], key: ["x", rule]}));
            assert_eq!(
                its.before,
                is_about_it.then_some(Goes::Before(key)),
                "{rule}"
            );
        }
    }
    let both = json!({"allow": [OURS], "ask": ["may-read"], "deny": ["may-read"]});
    assert_eq!(found(&FORM, both).before, Some(Goes::Before("deny")));
    let other_case = json!({"allow": [OURS], "ask": ["may-read /NO/Bark all"]});
    assert_eq!(
        found(&ANY_CASE, other_case).before,
        Some(Goes::Before("ask"))
    );
}

/// Claude Code goes by none of its permissions then. What others do, nobody knows.
#[test]
fn where_deny_or_ask_is_no_list_of_rules_nobody_says_that_a_session_can_read() {
    for odd in [
        json!("may-read"),
        json!([["may-read"]]),
        json!([{"rule": "may-read"}]),
        json!({"may-read": true}),
        json!(null),
        json!(["x", 7]),
    ] {
        for key in ["deny", "ask"] {
            let its = found(&FORM, json!({"allow": [OURS], key: odd}));
            assert_eq!(its.before, Some(Goes::Unknown(key)), "{odd}");
            assert_eq!(its.word(), "not understood");
            assert_eq!(Reads::of_found(&its, || true), Reads::Asks);
            let note =
                format!("What is under `{key}` in /etc/settings.json is not a list of rules");
            let notes = its.notes(Path::new("/etc/settings.json"));
            assert!(notes.starts_with(&note), "{notes}");
        }
    }
    // What is known goes first.
    let both = json!({"deny": 7, "ask": [7, "may-read"]});
    assert_eq!(found(&FORM, both).before, Some(Goes::Before("ask")));
}

#[test]
fn a_rule_of_somebody_else_may_name_the_link_or_the_real_place() {
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("disk")).unwrap();
    symlink(root.join("disk"), root.join("share")).unwrap();
    let its = ReadRule::for_data(&FORM, &root.join("share/bark"));
    // A link of the user's own, which bark's path does not have.
    symlink(root.join("disk"), root.join("theirs")).unwrap();
    for folder in ["share", "disk", "theirs"] {
        let theirs = format!("may-read {} all", root.join(folder).display());
        let settings = object(json!({"permissions": {"deny": [theirs]}}));
        let before = its.look(&settings).before;
        assert_eq!(before, Some(Goes::Before("deny")), "{folder}");
    }
}

/// No claim that a session can read, where it may not.
#[test]
fn what_it_says_of_other_rules() {
    let file = Path::new("/etc/settings.json");
    let its = found(&FORM, json!({"allow": [OURS], "ask": ["may-read"]}));
    assert_eq!(
        its.notes(file),
        "A rule of yours under `ask` in /etc/settings.json goes before the one of bark, and may be about the same folder. A \
        session may stop and ask you before it reads a file that another agent sent.\n"
    );
    assert_eq!(its.stays(file), "");
    assert_eq!(its.word(), "there, but another rule goes before it");
    assert_eq!(found(&FORM, json!({"allow": [OURS]})).word(), "there");
    assert_eq!(found(&FORM, json!({})).word(), "missing");
    assert_eq!(found(&FORM, json!({"allow": [OURS]})).notes(file), "");
}

/// Whoever moved bark's data has a rule that no bark knows again. It is named, and only the user takes it out.
#[test]
fn what_may_be_barks_from_another_data_folder_is_named_and_stays() {
    let file = Path::new("/etc/settings.json");
    let says = |rule: &str| {
        format!(
            "This rule in /etc/settings.json may be an older one of bark's. It stays: take it out by hand if it is. {rule}\n"
        )
    };
    for (theirs, is_named) in [
        ("may-read /old/files all", true),
        ("may-read /old//bark/files all", true),
        (r"may-read /old/a\*b/files all", true),
        ("may-read /old/a?b/files all", true),
        // bark would have written that `*` with a backslash.
        ("may-read /old/a*b/files all", false),
        ("may-read /old/files/one all", false),
        ("may-read /old/my-files all", false),
        ("may-read old/files all", false),
        ("may-read /old/files", false),
        ("may-write /old/files all", false),
    ] {
        for data in ["/no/bark", "/no/a?b"] {
            let its = rule(data);
            let mut settings = object(json!({"permissions": {"allow": [theirs]}}));
            let said = its.look(&settings).stays(file);
            let named = says(&format!("'{theirs}'"));
            assert_eq!(said, if is_named { named } else { String::new() });
            assert!(!its.take(&mut settings));
        }
    }
    // Whoever is to take it out has to know all of it.
    let long = format!("may-read /{}/files all", "long/".repeat(200));
    let said = found(&FORM, json!({"allow": [long]})).stays(file);
    assert!(said.contains(&long), "{said}");
    let many: Vec<_> = (0..402)
        .map(|n| format!("may-read /{n}/files all"))
        .collect();
    let said = found(&FORM, json!({ "allow": many })).stays(file);
    let first: String = many[..5]
        .iter()
        .map(|it| says(&format!("'{it}'")))
        .collect();
    assert_eq!(
        said,
        format!("{first}There are 397 more such rules in it.\n")
    );
}

#[test]
fn bark_hears_in_one_word_whether_sessions_can_read() {
    for (permissions, can_add, reads) in [
        (json!({"allow": [OURS]}), false, Reads::Free),
        (json!({}), true, Reads::NoRule),
        // `--write` would not do it either.
        (json!({}), false, Reads::Asks),
        (
            json!({"allow": [OURS], "ask": ["may-read"]}),
            true,
            Reads::Asks,
        ),
        // To add the rule would not help.
        (json!({"ask": ["may-read"]}), true, Reads::Asks),
        (json!(7), true, Reads::Asks),
    ] {
        assert_eq!(
            Reads::of_found(&found(&FORM, permissions), || can_add),
            reads
        );
    }
    let none = rule("/no/a?b").look(&Map::new());
    assert_eq!(none.word(), "none, for this path");
    assert_eq!(Reads::of_found(&none, || true), Reads::Asks);
    for reads in [Reads::Free, Reads::NoRule, Reads::Asks, Reads::HasToGo] {
        assert_eq!(Reads::of(reads.word()), Some(reads));
    }
    assert_eq!(Reads::of("free "), None);
}
