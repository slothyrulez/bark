//! The rule that lets the sessions of an agent program read the files that other agents sent.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use bark_client::received::{Form, Found, ReadRule, Reads, meets};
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
    ReadRule::for_data(&FORM, Path::new(data)).unwrap()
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
    let entry: Value = serde_json::from_str(&rule("/no/bark").entry()).unwrap();
    assert_eq!(entry, json!({"permissions": {"allow": [OURS]}}));
}

#[test]
fn a_letter_that_stands_for_more_gets_a_backslash() {
    let its = rule("/no/a*b[c] (d)");
    assert_eq!(its.text(), r"may-read /no/a\*b\[c] (d)/files all");
}

#[test]
fn for_a_path_that_no_rule_can_name_there_is_none_and_it_says_why() {
    let why = ReadRule::for_data(&FORM, Path::new("/no/a?b"))
        .err()
        .unwrap();
    assert_eq!(
        why,
        "bark has no rule for the files that other agents send: '/no/a?b/files' has a `?` in it, which no rule of Zebra can name. \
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
        let its = ReadRule::for_data(&FORM, &root.join("share/bark")).unwrap();
        its.text().to_owned()
    };
    let real = format!("may-read {}/disk/bark/files all", root.display());
    assert_eq!(text(), real);
    fs::create_dir_all(root.join("disk/bark/files")).unwrap();
    assert_eq!(text(), real);
}

/// Then it would open the database and the key.
#[test]
fn there_is_none_for_a_link_to_a_folder_that_has_the_data_of_bark_in_it() {
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    let data = root.join("bark");
    fs::create_dir_all(&data).unwrap();
    for to in [Path::new("/"), &root, &data] {
        symlink(to, data.join("files")).unwrap();
        let why = ReadRule::for_data(&FORM, &data).err().unwrap();
        assert!(why.contains("more than such files lies there"), "{why}");
        fs::remove_file(data.join("files")).unwrap();
    }
    fs::create_dir(root.join("disk")).unwrap();
    symlink(root.join("disk"), data.join("files")).unwrap();
    let its = ReadRule::for_data(&FORM, &data).unwrap();
    assert_eq!(its.text(), format!("may-read {}/disk all", root.display()));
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
        assert_eq!(its.put(&mut settings), Some(true));
        assert_eq!(Value::Object(settings.clone()), then);
        assert_eq!(its.put(&mut settings), Some(false));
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
        assert_eq!(its.look(&settings), None, "{odd}");
        assert_eq!(its.put(&mut settings), None);
        assert_eq!(Value::Object(settings), odd);
    }
}

fn found(form: &'static Form, permissions: Value) -> Found {
    let its = ReadRule::for_data(form, Path::new("/no/bark")).unwrap();
    its.look(&object(json!({ "permissions": permissions })))
        .unwrap()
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
            let its = found(&FORM, json!({"allow": [OURS], key: ["x", 7, rule]}));
            assert_eq!(its.before, is_about_it.then_some(key), "{rule}");
            assert_eq!(its.is_enough(), !is_about_it);
        }
    }
    let both = json!({"allow": [OURS], "ask": ["may-read"], "deny": ["may-read"]});
    assert_eq!(found(&FORM, both).before, Some("deny"));
    let other_case = json!({"allow": [OURS], "ask": ["may-read /NO/Bark all"]});
    assert_eq!(found(&ANY_CASE, other_case).before, Some("ask"));
}

#[test]
fn a_rule_of_somebody_else_may_name_the_link_or_the_real_place() {
    let root = TempDir::new().unwrap();
    let root = root.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("disk")).unwrap();
    symlink(root.join("disk"), root.join("share")).unwrap();
    let its = ReadRule::for_data(&FORM, &root.join("share/bark")).unwrap();
    for folder in ["share", "disk"] {
        let theirs = format!("may-read {} all", root.join(folder).display());
        let settings = object(json!({"permissions": {"deny": [theirs]}}));
        assert_eq!(
            its.look(&settings).unwrap().before,
            Some("deny"),
            "{folder}"
        );
    }
}

/// No claim that a session can read, where it may not.
#[test]
fn what_it_says_of_other_rules() {
    let file = Path::new("/etc/settings.json");
    let older = "may-read /old/bark/files all";
    let its = found(
        &FORM,
        json!({"allow": [older, "may-read /old/dog/files all", OURS], "ask": ["may-read"]}),
    );
    let stays = format!(
        "This rule in /etc/settings.json is for another folder of a bark, and is left alone: '{older}'\n"
    );
    assert_eq!(
        its.notes(file),
        format!(
            "A rule of yours under `ask` in /etc/settings.json goes before the one of bark, and may be about the same folder. A \
            session may stop and ask you before it reads a file that another agent sent.\n{stays}"
        )
    );
    assert_eq!(its.stays(file), stays);
    assert_eq!(its.word(), "there, but another rule goes before it");
    assert_eq!(found(&FORM, json!({"allow": [OURS]})).word(), "there");
    assert_eq!(found(&FORM, json!({})).word(), "missing");
    assert_eq!(found(&FORM, json!({"allow": [OURS]})).notes(file), "");
}

#[test]
fn bark_hears_in_one_word_whether_sessions_can_read() {
    let its = || ReadRule::for_data(&FORM, Path::new("/no/bark"));
    for (permissions, reads) in [
        (json!({"allow": [OURS]}), Reads::Free),
        (json!({}), Reads::NoRule),
        (json!({"allow": [OURS], "ask": ["may-read"]}), Reads::Asks),
        // To add the rule would not help.
        (json!({"ask": ["may-read"]}), Reads::Asks),
        (json!(7), Reads::Asks),
    ] {
        let settings = object(json!({ "permissions": permissions }));
        assert_eq!(Reads::in_settings(&its(), &settings), reads);
    }
    let none = ReadRule::for_data(&FORM, Path::new("/no/a?b"));
    assert_eq!(Reads::in_settings(&none, &Map::new()), Reads::Asks);
    for reads in [Reads::Free, Reads::NoRule, Reads::Asks] {
        assert_eq!(Reads::of(reads.word()), Some(reads));
    }
    assert_eq!(Reads::of("free "), None);
}
