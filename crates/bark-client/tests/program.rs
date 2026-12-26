//! Where the agent program of an extension is: the file that the `PATH` names. An extension looks once, and then
//! starts that file by its path. The system would look again for a bare name, and it also takes the folder that
//! the user happens to stand in, when the `PATH` has an empty part.

use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use bark_client::on_path;

fn program(file: &Path, mode: u32) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "#!/bin/sh\n").unwrap();
    fs::set_permissions(file, Permissions::from_mode(mode)).unwrap();
}

fn found(parts: &[&Path]) -> Option<PathBuf> {
    let path = std::env::join_paths(parts).unwrap();
    on_path("zebra", Some(&path))
}

#[test]
fn it_is_the_first_file_on_the_path_that_may_be_run() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let [none, folder, plain, first, second] =
        ["none", "folder", "plain", "first", "second"].map(|name| root.join(name));
    fs::create_dir(&none).unwrap();
    // A folder has the same right, and is no program.
    fs::create_dir_all(folder.join("zebra")).unwrap();
    program(&plain.join("zebra"), 0o644);
    program(&first.join("zebra"), 0o755);
    program(&second.join("zebra"), 0o755);

    let all = [&none, &folder, &plain, &first, &second].map(PathBuf::as_path);
    assert_eq!(found(&all), Some(first.join("zebra")));
    assert_eq!(found(&[&second, &first]), Some(second.join("zebra")));
    assert_eq!(found(&[&none, &folder, &plain]), None);
    assert_eq!(found(&[&root.join("not there")]), None);
    // Another name in the same folder is another program.
    assert_eq!(on_path("zebr", Some(first.as_os_str())), None);
}

/// One that this user may not run is passed over for the next one, as the system does it.
#[test]
fn only_a_file_that_this_user_may_run_counts() {
    let root = tempfile::tempdir().unwrap();
    let good = root.path().join("good");
    program(&good.join("zebra"), 0o700);
    for mode in [0o100, 0o500, 0o711] {
        let folder = root.path().join(format!("{mode:o}"));
        program(&folder.join("zebra"), mode);
        assert_eq!(
            found(&[&folder, &good]),
            Some(folder.join("zebra")),
            "{mode:o}"
        );
    }
    // The file is this user's, so the rights of its group and of all others say nothing for them. Whoever may
    // do all may run what anybody may.
    if rustix::process::geteuid().is_root() {
        return;
    }
    for mode in [0o010, 0o001, 0o077] {
        let folder = root.path().join(format!("{mode:o}"));
        program(&folder.join("zebra"), mode);
        assert_eq!(
            found(&[&folder, &good]),
            Some(good.join("zebra")),
            "{mode:o}"
        );
        assert_eq!(found(&[&folder]), None, "{mode:o}");
    }
}

/// An empty part of the `PATH` stands for the folder that this runs in, and so does a part that is no full path.
/// What lies there is whatever the folder holds that somebody stands in: a repository of somebody else.
#[test]
fn only_a_full_path_on_the_path_counts() {
    let root = tempfile::tempdir().unwrap();
    let here = std::env::current_dir().unwrap();
    // In the folder of this test, and one below it: where a part that is not full would lead.
    let lost = tempfile::tempdir_in(&here).unwrap();
    program(&lost.path().join("zebra"), 0o755);
    let below = lost.path().file_name().unwrap();

    for path in ["", ":", "::/usr/bin:", "."] {
        assert_eq!(on_path("zebra", Some(path.as_ref())), None, "{path:?}");
    }
    assert_eq!(on_path("zebra", Some(below)), None);
    let mut dotted = OsString::from("./");
    dotted.push(below);
    assert_eq!(on_path("zebra", Some(&dotted)), None);
    // Without a PATH there is nothing to look in.
    assert_eq!(on_path("zebra", None), None);

    // A full one after them still counts.
    program(&root.path().join("zebra"), 0o755);
    let mut path = OsString::from(":.:");
    path.push(root.path());
    assert_eq!(
        on_path("zebra", Some(&path)),
        Some(root.path().join("zebra"))
    );
}

/// It is started as the `PATH` named it: many programs look at the name that they were started by.
#[test]
fn a_link_is_given_as_the_path_names_it() {
    let root = tempfile::tempdir().unwrap();
    program(&root.path().join("real/zebra-1.2"), 0o755);
    fs::create_dir(root.path().join("bin")).unwrap();
    let link = root.path().join("bin/zebra");
    symlink(root.path().join("real/zebra-1.2"), &link).unwrap();
    assert_eq!(found(&[&root.path().join("bin")]), Some(link.clone()));
    // A link to nothing is no program.
    fs::remove_file(root.path().join("real/zebra-1.2")).unwrap();
    assert_eq!(found(&[&root.path().join("bin")]), None);
}
