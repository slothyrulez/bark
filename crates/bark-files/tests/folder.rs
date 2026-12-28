//! What of a session's folder may be sent.

use std::fs::{self, File};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;

use bark_files::{
    Fault, FileNameError, Folder, FolderId, Limits, Links, Refusal, Rules, Seen, Walked,
};
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
use tempfile::TempDir;

/// Each file holds its own name, a name with a slash at its end is a folder.
fn place(names: &[&str]) -> TempDir {
    let place = tempfile::tempdir().unwrap();
    for name in names {
        let path = place.path().join(name);
        if name.ends_with('/') {
            fs::create_dir_all(path).unwrap();
        } else {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name).unwrap();
        }
    }
    place
}

fn walk(place: &Path, rules: Rules, paths: &[&str]) -> Result<Walked, Refusal> {
    Folder::open(place, rules)?.walk(paths)
}

fn names(walked: &Walked) -> Vec<&str> {
    let names = walked.files.iter().map(|file| file.name.as_str());
    names.collect()
}

#[track_caller]
fn refuses(place: &Path, rules: Rules, paths: &[&str], fault: Fault, at: &str) {
    let refusal = walk(place, rules, paths).err().expect("a refusal");
    assert_eq!((refusal.fault(), refusal.at()), (fault, Some(at)));
}

#[test]
fn a_file_has_its_name_from_the_folder_on_its_size_and_its_hash() {
    let place = place(&["src/main.rs", "other"]);
    let folder = Folder::open(place.path(), Rules::default()).unwrap();
    let listed = folder.list(&["src/main.rs"]).unwrap();
    let [file] = &listed.files[..] else {
        panic!("{} files", listed.files.len());
    };
    assert_eq!(file.name.as_str(), "src/main.rs");
    assert_eq!(file.bytes, 11);
    assert_eq!(file.hash, *blake3::hash(b"src/main.rs").as_bytes());
    assert!(listed.left_out.is_empty());
}

#[test]
fn a_large_and_an_empty_file_have_the_hash_of_what_is_in_them() {
    let place = place(&[]);
    let large: Vec<u8> = (0..3_000_001_u32)
        .map(|n| n.to_le_bytes()[0] ^ n.to_le_bytes()[1])
        .collect();
    fs::write(place.path().join("large"), &large).unwrap();
    fs::write(place.path().join("empty"), "").unwrap();
    let folder = Folder::open(place.path(), Rules::default()).unwrap();
    let files = folder.list(&["large", "empty"]).unwrap().files;
    assert_eq!(
        (files[0].bytes, files[0].hash),
        (0, *blake3::hash(b"").as_bytes())
    );
    assert_eq!(
        (files[1].bytes, files[1].hash),
        (3_000_001, *blake3::hash(&large).as_bytes())
    );
}

#[test]
fn a_folder_brings_all_that_is_in_it_in_the_order_of_the_names() {
    let place = place(&["a/z", "a/b/c", "a/b/a", "a/hidden", "b"]);
    let walked = walk(place.path(), Rules::default(), &["a"]).unwrap();
    assert_eq!(names(&walked), ["a/b/a", "a/b/c", "a/hidden", "a/z"]);
}

#[test]
fn each_way_to_write_a_path_gives_the_same_name() {
    let place = place(&["a/b"]);
    // As on a Mac, where /tmp is a link.
    let link = place.path().with_extension("link");
    symlink(place.path(), &link).unwrap();
    for root in [place.path(), &link] {
        for from in [place.path(), &link] {
            let whole = from.join("a/b").to_str().unwrap().to_owned();
            // The path that the session has and the true one are known, not every other link to it.
            if root == place.path() && from == link {
                refuses(root, Rules::default(), &[&whole], Fault::Outside, &whole);
                continue;
            }
            let walked = walk(root, Rules::default(), &[&whole]).unwrap();
            assert_eq!(names(&walked), ["a/b"]);
        }
        for path in ["a/b", "./a/b", "a//b", "a/./b", "a", "a/", ".", "./"] {
            let walked = walk(root, Rules::default(), &[path]).unwrap();
            assert_eq!(names(&walked), ["a/b"], "{path}");
        }
    }
    fs::remove_file(link).unwrap();
}

#[test]
fn a_file_that_is_asked_for_twice_is_sent_once() {
    let place = place(&["a/b", "a/c"]);
    let walked = walk(place.path(), Rules::default(), &["a/b", "a", "./a/b"]).unwrap();
    assert_eq!(names(&walked), ["a/b", "a/c"]);
}

#[test]
fn nothing_outside_of_the_folder_is_sent() {
    let place = place(&["in/a", "out"]);
    let root = place.path().join("in");
    let out = place.path().join("out").to_str().unwrap().to_owned();
    let near = format!("{}side/a", root.to_str().unwrap());
    for path in [
        "../out",
        "x/../../out",
        "a/..",
        "..",
        "/",
        "/etc/passwd",
        &out,
        &near,
    ] {
        refuses(&root, Rules::default(), &[path], Fault::Outside, path);
    }
}

#[test]
fn a_link_refuses_the_send_wherever_it_is() {
    let place = place(&["in/a/b", "out/secret"]);
    let root = place.path().join("in");
    symlink("../out/secret", root.join("file")).unwrap();
    symlink("../out", root.join("folder")).unwrap();
    symlink("nowhere", root.join("a/broken")).unwrap();
    symlink("a/b", root.join("near")).unwrap();
    for (path, at) in [
        ("file", "file"),
        ("folder", "folder"),
        ("folder/", "folder"),
        ("folder/secret", "folder"),
        ("near", "near"),
        ("a", "a/broken"),
        // What is in a folder itself comes before what is in the folders there.
        (".", "file"),
    ] {
        refuses(&root, Rules::default(), &[path], Fault::Link, at);
    }
}

#[test]
fn links_can_be_left_out_and_are_told() {
    let place = place(&["a/b"]);
    symlink("b", place.path().join("a/link")).unwrap();
    let rules = || Rules {
        links: Links::LeaveOut,
        ..Rules::default()
    };
    let walked = walk(place.path(), rules(), &["a"]).unwrap();
    assert_eq!(names(&walked), ["a/b"]);
    assert_eq!(walked.left_out, ["a/link"]);
    // Whoever names it wants it.
    refuses(place.path(), rules(), &["a/link"], Fault::Link, "a/link");
}

/// A pipe would hold up whoever opens it.
#[test]
fn a_pipe_and_a_socket_refuse_the_send() {
    let place = place(&["a/b"]);
    let made = Command::new("mkfifo")
        .arg(place.path().join("a/pipe"))
        .status();
    assert!(made.unwrap().success());
    refuses(
        place.path(),
        Rules::default(),
        &["a"],
        Fault::Special,
        "a/pipe",
    );
    refuses(
        place.path(),
        Rules::default(),
        &["a/pipe"],
        Fault::Special,
        "a/pipe",
    );
    fs::remove_file(place.path().join("a/pipe")).unwrap();
    let _socket = UnixListener::bind(place.path().join("a/socket")).unwrap();
    refuses(
        place.path(),
        Rules::default(),
        &["a"],
        Fault::Special,
        "a/socket",
    );
}

#[test]
fn what_is_not_there_or_not_to_be_read_is_named() {
    let place = place(&["a/b", "locked", "shut/c"]);
    let at = |name: &str| place.path().join(name);
    for path in ["x", "a/x", "a/b/x", ""] {
        refuses(
            place.path(),
            Rules::default(),
            &[path],
            Fault::Missing,
            path,
        );
    }
    let set =
        |name: &str, mode| fs::set_permissions(at(name), fs::Permissions::from_mode(mode)).unwrap();
    set("locked", 0o000);
    set("shut", 0o000);
    if File::open(at("locked")).is_err() {
        // Not for root.
        let denied = Fault::Unreadable(std::io::ErrorKind::PermissionDenied);
        refuses(
            place.path(),
            Rules::default(),
            &["locked"],
            denied,
            "locked",
        );
        refuses(place.path(), Rules::default(), &["shut"], denied, "shut");
    }
    set("shut", 0o700);
}

/// As what is hidden: left out of a folder, and refused when it is asked for.
#[test]
fn a_name_that_some_agents_cannot_read_is_left_out_of_a_folder() {
    let place = place(&["a/b", "a/c.", "a/d~1/e", "a/f.con/g", "a/x.NUL", "h./i"]);
    let walked = walk(place.path(), Rules::default(), &["."]).unwrap();
    assert_eq!(names(&walked), ["a/b", "a/f.con/g"]);
    assert_eq!(walked.left_out, ["a/c.", "a/d~1", "a/x.NUL", "h."]);
    // A folder may be called like a device, also when it is asked for.
    let walked = walk(place.path(), Rules::default(), &["a/f.con"]).unwrap();
    assert_eq!(names(&walked), ["a/f.con/g"]);
    let fault = Fault::Name(FileNameError::HardToRead);
    for path in ["a/c.", "a/d~1", "a/d~1/e", "a/x.NUL", "h."] {
        refuses(place.path(), Rules::default(), &[path], fault, path);
    }
    // Nothing else is in it.
    refuses(place.path(), Rules::default(), &["h.", "a"], fault, "h.");
}

#[test]
fn a_name_that_the_other_side_would_refuse_is_not_sent() {
    let place = place(&["a/b\nc", "d\\e"]);
    let fault = Fault::Name(FileNameError::Character);
    refuses(place.path(), Rules::default(), &["a"], fault, "a/b\nc");
    refuses(place.path(), Rules::default(), &["d\\e"], fault, "d\\e");
}

#[test]
#[cfg(target_os = "linux")] // A Mac makes no such file.
fn a_name_that_is_no_text_refuses_the_send() {
    use std::os::unix::ffi::OsStrExt as _;
    let place = place(&["a/b"]);
    let name = std::ffi::OsStr::from_bytes(b"a/\xff");
    fs::write(place.path().join(name), "").unwrap();
    let fault = Fault::Name(FileNameError::NotText);
    refuses(place.path(), Rules::default(), &["a"], fault, "a/\u{fffd}");
}

#[test]
#[cfg(target_os = "linux")] // On a Mac they are one file.
fn two_files_that_would_be_one_on_a_mac_refuse_the_send() {
    let place = place(&["a/Read", "a/read"]);
    refuses(
        place.path(),
        Rules::default(),
        &["a"],
        Fault::Same,
        "a/read",
    );
}

#[test]
fn the_limits_count_all_paths_together() {
    let place = place(&["a/1", "a/2", "b/3"]);
    let rules = |files, bytes| Rules {
        limits: Limits {
            files,
            bytes,
            names: 100,
            folders: 100,
        },
        ..Rules::default()
    };
    assert!(walk(place.path(), rules(3, 9), &["a", "b"]).is_ok());
    let most = Fault::TooMany { most: 2 };
    refuses(place.path(), rules(2, 9), &["a", "b"], most, "b/3");
    let most = Fault::TooLarge { most: 8 };
    refuses(place.path(), rules(3, 8), &["a", "b"], most, "b/3");
}

/// A file with a hole takes no room, and its size is no lie.
#[test]
fn a_file_of_a_huge_size_is_refused_before_it_is_read() {
    let place = place(&[]);
    let file = File::create(place.path().join("huge")).unwrap();
    file.set_len(1 << 40).unwrap();
    let most = Limits::default().bytes;
    let folder = Folder::open(place.path(), Rules::default()).unwrap();
    let refusal = folder.list(&["huge"]).err().expect("a refusal");
    assert_eq!(refusal.fault(), Fault::TooLarge { most });
}

/// Folders without a file cost time as well.
#[test]
fn the_walk_has_an_end() {
    let place = place(&["a/1/", "a/2/", "a/3/", "a/f", "b"]);
    let rules = |entries| Rules {
        entries,
        ..Rules::default()
    };
    let walked = walk(place.path(), rules(6), &["a", "b"]).unwrap();
    assert_eq!(names(&walked), ["a/f", "b"]);
    // At the last path, and in the middle of a folder, which is not read to its end.
    refuses(
        place.path(),
        rules(5),
        &["a", "b"],
        Fault::TooMuchToWalk { most: 5 },
        "b",
    );
    refuses(
        place.path(),
        rules(4),
        &["a", "b"],
        Fault::TooMuchToWalk { most: 4 },
        "a",
    );
}

#[test]
fn a_folder_without_a_file_is_told() {
    let place = place(&["a/b", "a/empty/", "a/deep/er/", "none/"]);
    let walked = walk(place.path(), Rules::default(), &["a"]).unwrap();
    assert_eq!(names(&walked), ["a/b"]);
    assert_eq!(walked.left_out, ["a/deep/er", "a/empty"]);
    refuses(
        place.path(),
        Rules::default(),
        &["none"],
        Fault::Nothing,
        "none",
    );
    refuses(
        place.path(),
        Rules::default(),
        &["a", "none"],
        Fault::Nothing,
        "none",
    );
    let nothing: [&str; 0] = [];
    let refusal = walk(place.path(), Rules::default(), &nothing)
        .err()
        .expect("a refusal");
    assert_eq!((refusal.fault(), refusal.at()), (Fault::Nothing, None));
}

#[test]
fn names_can_be_refused_and_left_out() {
    let place = place(&[
        "a/.env",
        "a/b",
        "c/.git/config",
        "c/.git/x/y",
        "c/d",
        "e/.gitignore",
    ]);
    let rules = || Rules {
        refused: vec![".env".into()],
        left_out: vec![".git".into()],
        hidden: true,
        ..Rules::default()
    };
    refuses(place.path(), rules(), &["a"], Fault::NotSent, "a/.env");
    refuses(place.path(), rules(), &["a/.env"], Fault::NotSent, "a/.env");
    refuses(
        place.path(),
        rules(),
        &["f/g/.git/h"],
        Fault::NotSent,
        "f/g/.git",
    );
    let walked = walk(place.path(), rules(), &["c", "e"]).unwrap();
    assert_eq!(names(&walked), ["c/d", "e/.gitignore"]);
    assert_eq!(walked.left_out, ["c/.git"]);
    // Whoever names it wants it.
    for path in ["c/.git", "c/.git/config", "c/.git/x/y"] {
        refuses(place.path(), rules(), &[path], Fault::NotSent, "c/.git");
    }
}

#[test]
fn what_is_hidden_is_left_out_at_any_depth_and_told() {
    let place = place(&["a", ".git/x", "b/.venv/lib/y", "b/.env", "b/c", "b/..g/h"]);
    symlink("a", place.path().join(".link")).unwrap();
    let walked = walk(place.path(), Rules::default(), &["."]).unwrap();
    assert_eq!(names(&walked), ["a", "b/c"]);
    assert_eq!(
        walked.left_out,
        [".git", ".link", "b/..g", "b/.env", "b/.venv"]
    );
    // Whoever names it wants it.
    for (path, at) in [
        (".git", ".git"),
        (".git/x", ".git"),
        ("b/.env", "b/.env"),
        ("b/.venv/lib/y", "b/.venv"),
    ] {
        refuses(place.path(), Rules::default(), &[path], Fault::Hidden, at);
    }
    // The session may work in one.
    let inside = walk(&place.path().join("b/.venv"), Rules::default(), &["lib"]).unwrap();
    assert_eq!(names(&inside), ["lib/y"]);
    let rules = Rules {
        hidden: true,
        ..Rules::default()
    };
    assert_eq!(
        names(&walk(place.path(), rules, &["b"]).unwrap()),
        ["b/..g/h", "b/.env", "b/.venv/lib/y", "b/c"]
    );
}

/// Whoever reads later, for another machine, has only the name. It has to pass the same rules again.
#[test]
fn a_file_is_read_by_the_same_rules_as_it_was_found() {
    let place = place(&["a", ".env", ".git/x", "b/key", "c/d"]);
    let rules = Rules {
        refused: vec!["key".into()],
        left_out: vec!["c".into()],
        ..Rules::default()
    };
    let folder = Folder::open(place.path(), rules).unwrap();
    for (name, fault, at) in [
        (".env", Fault::Hidden, ".env"),
        (".git/x", Fault::Hidden, ".git"),
        ("b/key", Fault::NotSent, "b/key"),
        ("c/d", Fault::NotSent, "c"),
    ] {
        let file = Seen {
            name: name.parse().unwrap(),
            bytes: name.len() as u64,
        };
        for refusal in [folder.read(&file).map(drop), folder.hash(&file).map(drop)] {
            let refusal = refusal.unwrap_err();
            assert_eq!((refusal.fault(), refusal.at()), (fault, Some(at)));
        }
    }
}

/// It is not sent, so nobody has to look into it.
#[test]
fn a_hidden_folder_that_cannot_be_read_refuses_nothing() {
    let place = place(&["a", ".b/c"]);
    let set = |mode| {
        fs::set_permissions(place.path().join(".b"), fs::Permissions::from_mode(mode)).unwrap()
    };
    set(0o000);
    let walked = walk(place.path(), Rules::default(), &["."]);
    set(0o700);
    assert_eq!(walked.unwrap().left_out, [".b"]);
}

#[test]
fn more_folders_than_the_other_side_takes_are_refused() {
    let place = place(&["a/b/1", "a/c/2"]);
    let rules = Rules {
        limits: Limits {
            folders: 2,
            ..Limits::default()
        },
        ..Rules::default()
    };
    refuses(
        place.path(),
        rules,
        &["a"],
        Fault::TooManyFolders { most: 2 },
        "a/c/2",
    );
}

#[test]
fn a_folder_with_names_that_are_too_long_together_is_refused() {
    let place = place(&["a/bcd", "a/efg"]);
    let rules = Rules {
        limits: Limits {
            names: 9,
            ..Limits::default()
        },
        ..Rules::default()
    };
    refuses(
        place.path(),
        rules,
        &["a"],
        Fault::LongNames { most: 9 },
        "a/efg",
    );
}

/// A Mac opens `.env` for `.ENV`.
#[test]
fn a_name_is_refused_in_any_case() {
    let place = place(&["a/.ENV"]);
    let rules = Rules {
        refused: vec![".env".into()],
        ..Rules::default()
    };
    refuses(place.path(), rules, &["a"], Fault::NotSent, "a/.ENV");
}

#[test]
fn nothing_of_bark_is_sent() {
    let place = place(&["share/bark/data", "share/other", "bark"]);
    let rules = || Rules {
        own: vec![
            place.path().join("share/bark"),
            place.path().join("not/there"),
        ],
        ..Rules::default()
    };
    for path in [".", "share", "share/bark", "share/bark/data"] {
        refuses(place.path(), rules(), &[path], Fault::Own, "share/bark");
    }
    let walked = walk(place.path(), rules(), &["share/other", "bark"]).unwrap();
    assert_eq!(names(&walked), ["bark", "share/other"]);
    // A session that works in there.
    fs::create_dir(place.path().join("share/bark/deep")).unwrap();
    for root in ["share/bark", "share/bark/deep"] {
        let refusal = Folder::open(&place.path().join(root), rules())
            .err()
            .expect("a refusal");
        assert_eq!(refusal.fault(), Fault::Own);
    }
}

/// Then nobody can tell whether the session works in it.
#[test]
fn a_folder_of_bark_that_cannot_be_looked_at_refuses_all() {
    let place = place(&["shut/bark/data", "work/a"]);
    let shut = place.path().join("shut");
    let set = |mode| fs::set_permissions(&shut, fs::Permissions::from_mode(mode)).unwrap();
    set(0o000);
    let root = fs::read_dir(&shut).is_ok();
    let rules = Rules {
        own: vec![shut.join("bark")],
        ..Rules::default()
    };
    let opened = Folder::open(&place.path().join("work"), rules);
    set(0o700);
    let denied = Fault::Unreadable(std::io::ErrorKind::PermissionDenied);
    if !root {
        assert_eq!(opened.err().expect("a refusal").fault(), denied);
    }
}

/// An agent program that is started from here must not get the folder.
#[test]
#[cfg(target_os = "linux")] // It reads /proc.
fn no_other_program_gets_the_open_folder() {
    let place = place(&["a"]);
    let _folder = Folder::open(place.path(), Rules::default()).unwrap();
    let list = Command::new("ls")
        .args(["-l", "/proc/self/fd"])
        .output()
        .unwrap();
    let list = String::from_utf8(list.stdout).unwrap();
    assert!(list.contains(" -> "), "{list}");
    assert!(!list.contains(place.path().to_str().unwrap()), "{list}");
}

/// By what the folder is, not by how its path is written.
#[test]
fn a_session_that_works_in_the_home_folder_or_above_can_be_refused() {
    let place = place(&["home/me/work/a", "home/other/b"]);
    let at = |name: &str| place.path().join(name);
    symlink("home/me", at("link")).unwrap();
    let rules = || Rules {
        too_wide: vec![at("link")],
        ..Rules::default()
    };
    for root in ["home/me", "link", "home", ".", "home/me/work/.."] {
        let refusal = Folder::open(&at(root), rules()).err().expect("a refusal");
        assert_eq!(refusal.fault(), Fault::TooWide, "{root}");
    }
    for root in ["home/me/work", "home/other"] {
        assert!(Folder::open(&at(root), rules()).is_ok(), "{root}");
    }
    assert!(Folder::open(&at("home/me"), Rules::default()).is_ok());
}

#[test]
fn a_session_that_works_in_the_home_folder_or_above_is_refused_unless_told_otherwise() {
    let home = std::env::home_dir().unwrap();
    for root in [&home, Path::new("/")] {
        let refusal = Folder::open(root, Rules::default())
            .err()
            .expect("a refusal");
        assert_eq!(refusal.fault(), Fault::TooWide);
        let said = refusal.to_string();
        assert!(
            said.contains("start the session in a project's folder"),
            "{said}"
        );
    }
    let rules = Rules {
        too_wide: Vec::new(),
        ..Rules::default()
    };
    assert!(Folder::open(&home, rules).is_ok());
}

const WRONG_HOME: &str = "BARK_FILES_WRONG_HOME";

/// Not a test by itself: it runs where `HOME` is wrong.
#[test]
fn opens_no_home_where_home_is_wrong() {
    let Some(home) = std::env::var_os(WRONG_HOME) else {
        return;
    };
    for root in [Path::new(&home), Path::new("/")] {
        let refusal = Folder::open(root, Rules::default())
            .err()
            .expect("a refusal");
        assert_eq!(refusal.fault(), Fault::TooWide);
    }
    println!("it was so");
}

#[track_caller]
fn opens_none_of(this: &Path, home: &Path) {
    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "opens_no_home_where_home_is_wrong",
            "--nocapture",
        ])
        .env(WRONG_HOME, this)
        .env("HOME", home)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&child.stdout);
    assert!(said.contains("it was so"), "{home:?}: {said}");
}

/// It need not be the one that the system knows.
#[test]
fn a_home_of_the_users_own_choice_is_one() {
    let home = place(&["a"]);
    opens_none_of(home.path(), home.path());
}

/// Else whoever has a wrong one sends from the whole disk. The system knows the home folder too.
#[test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "only here the system has it in a file"
)]
fn a_wrong_home_does_not_open_the_right_one() {
    let not_a_folder = place(&["file"]);
    let file = not_a_folder.path().join("file");
    // The second is there, seen from the folder that the tests run in. The last is a folder, and not the right one.
    for home in [
        Path::new("/nowhere/at/all"),
        Path::new("src"),
        &file,
        not_a_folder.path(),
    ] {
        opens_none_of(&std::env::home_dir().unwrap(), home);
    }
}

#[test]
fn where_no_home_folder_can_be_found_nothing_is_sent() {
    let place = place(&["a"]);
    let gone = place.path().join("gone");
    let rules = |too_wide| Rules {
        too_wide,
        ..Rules::default()
    };
    for homes in [
        vec![gone.clone()],
        vec!["".into()],
        vec!["src".into(), gone.clone()],
    ] {
        let refusal = Folder::open(place.path(), rules(homes))
            .err()
            .expect("a refusal");
        assert_eq!(refusal.fault(), Fault::NoHome);
    }
    let other = tempfile::tempdir().unwrap();
    assert!(Folder::open(place.path(), rules(vec![gone, other.path().to_owned()])).is_ok());
}

#[test]
fn what_is_left_out_is_told_once() {
    let place = place(&["a/b", "a/.c"]);
    let walked = walk(place.path(), Rules::default(), &["a", ".", "a"]).unwrap();
    assert_eq!(walked.left_out, ["a/.c"]);
}

/// So whoever knows which folder it was can tell that another one is at its path.
#[test]
fn an_open_folder_says_which_one_it_is() {
    let place = place(&["work/a", "other/a"]);
    let [work, other, old] = ["work", "other", "old"].map(|name| place.path().join(name));
    let [first, second] = [&work, &other].map(|path| FolderId::of(path).unwrap());
    assert_ne!(first, second);
    let folder = Folder::open(&work, Rules::default()).unwrap();
    fs::rename(&work, &old).unwrap();
    symlink(&other, &work).unwrap();
    assert_eq!(folder.id().unwrap(), first);
    let folder = Folder::open(&work, Rules::default()).unwrap();
    assert_eq!(folder.id().unwrap(), second);
    assert_eq!(FolderId::of(&work).unwrap(), second);
}

#[test]
fn a_session_without_a_folder_sends_nothing() {
    let place = place(&["a"]);
    for (root, fault) in [("gone", Fault::Missing), ("a", Fault::Special)] {
        let opened = Folder::open(&place.path().join(root), Rules::default());
        assert_eq!(opened.err().expect("a refusal").fault(), fault);
    }
}

/// A Mac gives a program 256 open files.
#[test]
fn a_deep_folder_does_not_use_up_the_open_files() {
    let place = tempfile::tempdir().unwrap();
    let deep = "d/".repeat(63) + "file";
    fs::create_dir_all(place.path().join(&deep).parent().unwrap()).unwrap();
    fs::write(place.path().join(&deep), "").unwrap();
    // Each test has a process of its own.
    let before = getrlimit(Resource::Nofile);
    let few = Rlimit {
        current: Some(40),
        ..before
    };
    setrlimit(Resource::Nofile, few).unwrap();
    let folder = Folder::open(place.path(), Rules::default()).unwrap();
    let listed = folder.list(&["."]);
    setrlimit(Resource::Nofile, before).unwrap();
    assert_eq!(listed.unwrap().files[0].name.as_str(), deep);
}

/// They are told as text, and each is found from the top again. Without an end they would fill the memory.
#[test]
fn a_folder_that_is_too_deep_or_long_is_refused_also_without_a_file() {
    let place = place(&["a", &"d/".repeat(65)]);
    let deep = "d/".repeat(64) + "d";
    refuses(
        place.path(),
        Rules::default(),
        &["."],
        Fault::Name(FileNameError::TooDeep),
        &deep,
    );
    let long = [&"l".repeat(250); 5]
        .map(|part| format!("{part}/"))
        .concat();
    let place = self::place(&["a", &long]);
    refuses(
        place.path(),
        Rules::default(),
        &["."],
        Fault::Name(FileNameError::TooLong),
        long.trim_end_matches('/'),
    );
}

#[test]
fn no_error_says_a_name() {
    let place = place(&["a"]);
    let refusal = walk(place.path(), Rules::default(), &["secret"])
        .err()
        .expect("a refusal");
    assert_eq!(refusal.to_string(), "it is not there");
    assert_eq!(format!("{refusal:?}"), "Refusal(Missing)");
}
