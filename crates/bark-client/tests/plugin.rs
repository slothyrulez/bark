//! A plugin of more than one file, all of them bark's.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;

use bark_client::own::{Lies, Texts};
use bark_client::plugin::{Plugin, PluginFile, PluginPlan};
use bark_client::setup::NOTHING;
use tempfile::TempDir;

const IN_PART: &str = ". Only a part is in";

static FILES: [PluginFile; 2] = [
    PluginFile {
        name: "code.js",
        does: "does the work",
        texts: Texts(&[
            "start(\"/the/path/of/bark\");\n",
            "older(\"/the/path/of/bark\");\n",
        ]),
    },
    PluginFile {
        name: "about.txt",
        does: "says what that is",
        texts: Texts(&["about\n", "was about\n"]),
    },
];
const BARK: &str = "/opt/bark";
const CODE: &str = "start(\"/opt/bark\");\n";

fn plugin() -> (TempDir, Plugin) {
    let above = tempfile::tempdir().unwrap();
    let folder = above.path().join("plugins/bark");
    let files = &FILES;
    (above, Plugin { folder, files })
}

fn plan(plugin: &Plugin) -> PluginPlan {
    plugin.plan(BARK).unwrap_or_else(|why| panic!("{why}"))
}

fn read(plugin: &Plugin) -> [String; 2] {
    ["code.js", "about.txt"].map(|name| fs::read_to_string(plugin.folder.join(name)).unwrap())
}

#[test]
fn what_is_missing_is_written_for_its_user_alone_and_then_nothing_is_to_do() {
    let (_above, plugin) = plugin();
    let first = plan(&plugin);
    assert!(!first.is_there());
    assert_eq!(first.can_be_done(), Ok(()));
    let shown = "- `code.js` does the work\n- `about.txt` says what that is\n";
    assert_eq!(first.shown(), shown);
    assert!(!plugin.folder.exists());

    assert_eq!(first.carry_out(IN_PART), Ok(String::new()));
    assert_eq!(read(&plugin), [CODE, "about\n"]);
    let code = fs::metadata(plugin.folder.join("code.js")).unwrap();
    assert_eq!(code.permissions().mode() & 0o777, 0o600);
    let then = plan(&plugin);
    assert!(then.is_there());
    let shown = "- `code.js` does the work. It is there already\n- `about.txt` says what that is. It is there already\n";
    assert_eq!(then.shown(), shown);
}

#[test]
fn all_files_are_shown_whole_with_the_bark_that_they_start() {
    let (_above, plugin) = plugin();
    let folder = plugin.folder.display();
    let whole = format!("{folder}/code.js:\n\n{CODE}\n{folder}/about.txt:\n\nabout\n");
    assert_eq!(plugin.whole(BARK), whole);
}

#[test]
fn a_file_of_another_bark_and_one_with_an_older_text_are_replaced() {
    let (_above, plugin) = plugin();
    fs::create_dir_all(&plugin.folder).unwrap();
    fs::write(plugin.folder.join("code.js"), "older(\"/other/bark\");\n").unwrap();
    fs::write(plugin.folder.join("about.txt"), "was about\n").unwrap();
    let plan = plan(&plugin);
    assert!(!plan.is_there());
    assert_eq!(plan.can_be_done(), Ok(()));
    let place = "It would take the place of the one of bark that is there now, which";
    let shown = format!(
        "- `code.js` does the work. {place} starts another bark\n- `about.txt` says what that is. {place} has an older text\n"
    );
    assert_eq!(plan.shown(), shown);
    let said = "It took the place of a file of bark that started another bark.\nIt took the place of a file of bark that \
        had an older text.\n";
    assert_eq!(plan.carry_out(IN_PART), Ok(said.into()));
    assert_eq!(read(&plugin), [CODE, "about\n"]);
}

/// One that starts no bark is right for each of them. A link to one that is right stays too.
#[test]
fn only_what_is_not_right_is_written() {
    let (above, plugin) = plugin();
    plan(&plugin).carry_out(IN_PART).unwrap();
    let (about, kept) = (plugin.folder.join("about.txt"), above.path().join("kept"));
    fs::rename(&about, &kept).unwrap();
    symlink(&kept, &about).unwrap();
    let other = plugin
        .plan("/other/bark")
        .unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(other.can_be_done(), Ok(()));
    other.carry_out(IN_PART).unwrap();
    assert_eq!(read(&plugin), ["start(\"/other/bark\");\n", "about\n"]);
    assert!(about.is_symlink());
}

/// Something into the place of a file, which is the second path. The first is a folder beside the plugin.
type Puts = fn(&Path, &Path);

#[test]
fn what_is_in_the_way_is_said_before_anything_is_written() {
    let cases: [(&str, Puts); 4] = [
        ("about.txt is not as bark writes it", |_, about| {
            fs::write(about, "mine").unwrap();
        }),
        ("about.txt is not as bark writes it", |_, about| {
            fs::write(about, "x".repeat(300_000)).unwrap();
        }),
        ("about.txt is not as bark writes it", |_, about| {
            symlink("/nowhere", about).unwrap();
        }),
        ("about.txt is a link", |above, about| {
            fs::write(above.join("kept"), "was about\n").unwrap();
            symlink(above.join("kept"), about).unwrap();
        }),
    ];
    for (says, is) in cases {
        let (above, plugin) = plugin();
        fs::create_dir_all(&plugin.folder).unwrap();
        is(above.path(), &plugin.folder.join("about.txt"));
        let why = plan(&plugin).can_be_done().unwrap_err();
        assert!(why.contains(says), "{why}");
        assert!(why.contains(", so nothing changed: "), "{why}");
        assert!(!plugin.folder.join("code.js").exists());
    }

    let (_above, plugin) = plugin();
    fs::create_dir_all(&plugin.folder).unwrap();
    let may = |mode| fs::set_permissions(&plugin.folder, fs::Permissions::from_mode(mode)).unwrap();
    may(0o500);
    let why = plan(&plugin).can_be_done().unwrap_err();
    may(0o700);
    assert!(why.contains("cannot write into the folder"), "{why}");
}

#[test]
fn where_it_cannot_tell_what_is_there_nothing_is_planned() {
    let (above, plugin) = plugin();
    fs::write(above.path().join("plugins"), "").unwrap();
    let Err(why) = plugin.plan(BARK) else {
        panic!("a plan");
    };
    let why = why.to_string();
    assert!(why.contains("code.js cannot be read: "), "{why}");
}

/// Its caller says what is there then.
#[test]
fn it_says_whether_a_file_was_written_before_one_that_cannot_be() {
    for (blocked, was_written) in [("code.js", false), ("about.txt", true)] {
        let (_above, plugin) = plugin();
        let plan = plan(&plugin);
        // Since the plan was made.
        fs::create_dir_all(plugin.folder.join(blocked)).unwrap();
        let why = plan.carry_out(IN_PART).unwrap_err();
        assert!(why.contains(blocked), "{why}");
        let then = if was_written { IN_PART } else { NOTHING };
        assert!(why.ends_with(then), "{why}");
        assert_eq!(plugin.folder.join("code.js").is_file(), was_written);
    }
}

#[test]
fn bark_knows_only_its_own_files() {
    let (_above, plugin) = plugin();
    fs::create_dir_all(&plugin.folder).unwrap();
    let [code, about] = &FILES;
    let known = |file: &PluginFile, text: &str| {
        fs::write(plugin.path(file), text).unwrap();
        match plugin.lies(file).unwrap_or_else(|why| panic!("{why}")) {
            Lies::Own { its, is_link } => {
                assert!(!is_link);
                Some((its.bark, its.is_now))
            }
            Lies::Nothing => panic!("nothing"),
            Lies::Foreign => None,
        }
    };
    assert_eq!(known(code, CODE), Some((Some(BARK.into()), true)));
    let older = known(code, "older(\"/opt/bark\");\n");
    assert_eq!(older, Some((Some(BARK.into()), false)));
    for text in [
        "",
        "about\n",
        "start(\"/opt/bark\");",
        "start(\"/opt/bark\"); more();\n",
        "start(\"bark\");\n",
        "start(\"/opt/other\");\n",
        "start(\"/opt\\u002fbark\");\n",
    ] {
        assert_eq!(known(code, text), None, "{text}");
    }
    assert_eq!(known(about, "about\n"), Some((None, true)));
    assert_eq!(known(about, "was about\n"), Some((None, false)));
    for text in ["", "about", "about\n\n", CODE] {
        assert_eq!(known(about, text), None, "{text}");
    }
}
