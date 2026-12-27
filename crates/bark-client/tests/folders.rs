use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use bark_client::{Exposed, FolderError, Folders, open_private, runtime_in};

fn locate(variables: &[(&str, &str)]) -> Result<Folders, FolderError> {
    Folders::locate(|name| {
        let (_, value) = variables.iter().find(|(known, _)| *known == name)?;
        Some(OsString::from(value))
    })
}

fn folders(config: &str, data: &str, runtime: &str) -> Folders {
    Folders {
        config: config.into(),
        data: data.into(),
        runtime: runtime.into(),
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
}

const HOME: (&str, &str) = ("HOME", "/home/a");
const RUNTIME: (&str, &str) = ("XDG_RUNTIME_DIR", "/run/user/1000");

#[test]
fn the_folders_follow_xdg() {
    assert_eq!(
        locate(&[HOME, RUNTIME]).unwrap(),
        folders(
            "/home/a/.config/bark",
            "/home/a/.local/share/bark",
            "/run/user/1000/bark"
        )
    );
    assert_eq!(
        locate(&[
            HOME,
            RUNTIME,
            ("XDG_CONFIG_HOME", "/c"),
            ("XDG_DATA_HOME", "/d")
        ])
        .unwrap(),
        folders("/c/bark", "/d/bark", "/run/user/1000/bark")
    );
}

/// The XDG rules say so for relative paths, and for empty variables.
#[test]
fn xdg_variables_that_are_empty_or_relative_are_ignored() {
    for value in ["", "here"] {
        assert_eq!(
            locate(&[
                HOME,
                RUNTIME,
                ("XDG_CONFIG_HOME", value),
                ("XDG_DATA_HOME", value)
            ])
            .unwrap(),
            folders(
                "/home/a/.config/bark",
                "/home/a/.local/share/bark",
                "/run/user/1000/bark"
            )
        );
    }
}

#[test]
fn barks_own_variables_win_and_need_nothing_else() {
    let own = [
        ("BARK_CONFIG_DIR", "/1"),
        ("BARK_DATA_DIR", "/2"),
        ("BARK_RUNTIME_DIR", "/3"),
    ];
    assert_eq!(locate(&own).unwrap(), folders("/1", "/2", "/3"));
    let all = [&own[..], &[HOME, RUNTIME, ("XDG_CONFIG_HOME", "/c")]].concat();
    assert_eq!(locate(&all).unwrap(), folders("/1", "/2", "/3"));
}

/// Hooks and the node run in different folders, so a relative path would mean different places.
#[test]
fn a_folder_that_cannot_be_known_is_an_error_that_names_the_variable() {
    for (variables, name) in [
        (
            vec![HOME, RUNTIME, ("BARK_DATA_DIR", "data")],
            "BARK_DATA_DIR",
        ),
        (vec![HOME, RUNTIME, ("BARK_DATA_DIR", "")], "BARK_DATA_DIR"),
        (vec![RUNTIME], "BARK_CONFIG_DIR"),
        (vec![RUNTIME, ("HOME", "a")], "BARK_CONFIG_DIR"),
    ] {
        let error = locate(&variables).unwrap_err().to_string();
        assert!(error.contains(name), "{variables:?} gave: {error}");
    }
}

#[test]
fn the_socket_has_a_usual_place_where_the_variable_is_missing() {
    for variables in [&[HOME][..], &[HOME, ("XDG_RUNTIME_DIR", "run")]] {
        let found = locate(variables);
        let usual = match cfg!(target_os = "macos") {
            true => Some("/home/a/.local/state".into()),
            // Not there on every computer.
            false => runtime_in(Path::new("/run/user")),
        };
        match usual {
            Some(usual) => assert_eq!(found.unwrap().runtime, usual.join("bark")),
            None => {
                let error = found.unwrap_err().to_string();
                assert!(error.contains("BARK_RUNTIME_DIR"), "{error}");
            }
        }
    }
}

#[test]
fn a_usual_place_that_others_could_use_is_not_taken() {
    let users = tempfile::tempdir().unwrap();
    assert_eq!(runtime_in(users.path()), None, "not there");
    let own = users
        .path()
        .join(rustix::process::getuid().as_raw().to_string());
    fs::create_dir(&own).unwrap();
    for (mode, is_taken) in [
        (0o700, true),
        (0o710, false),
        (0o701, false),
        (0o777, false),
    ] {
        fs::set_permissions(&own, Permissions::from_mode(mode)).unwrap();
        let taken = runtime_in(users.path());
        assert_eq!(taken, is_taken.then(|| own.clone()), "{mode:o}");
    }
    fs::remove_dir(&own).unwrap();
    fs::write(&own, "").unwrap();
    fs::set_permissions(&own, Permissions::from_mode(0o700)).unwrap();
    assert_eq!(runtime_in(users.path()), None, "no folder");
    fs::remove_file(&own).unwrap();
    let real = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(real.path(), &own).unwrap();
    assert_eq!(runtime_in(users.path()), None, "somebody else chose it");
}

/// The node locks two of them, and would find its own lock. A link hides that they are the same.
#[test]
fn no_two_folders_may_be_the_same() {
    let root = tempfile::tempdir().unwrap();
    let real = root.path().join("real");
    std::fs::create_dir(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let other = root.path().join("other");
    for (config, data, runtime) in [
        (&other, &real, &real),
        (&other, &real, &link),
        (&real, &other, &link),
        (&real, &link, &other),
    ] {
        let folders = Folders {
            config: config.clone(),
            data: data.clone(),
            runtime: runtime.clone(),
        };
        let error = folders.prepare().unwrap_err();
        assert!(matches!(error, FolderError::Shared), "{error}");
    }
}

/// Otherwise the key would lie beside the database it opens.
#[test]
fn configuration_and_data_need_folders_of_their_own() {
    let same = [
        RUNTIME,
        ("BARK_CONFIG_DIR", "/a/b"),
        ("BARK_DATA_DIR", "/a/b/"),
    ];
    assert!(matches!(locate(&same), Err(FolderError::Shared)));
}

fn under(root: &Path) -> Folders {
    Folders {
        config: root.join("config/bark"),
        data: root.join("data/bark"),
        runtime: root.join("run/bark"),
    }
}

#[test]
fn folders_are_made_private() {
    let root = tempfile::tempdir().unwrap();
    let folders = under(root.path());
    assert_eq!(folders.prepare().unwrap(), []);
    for path in [&folders.config, &folders.data, &folders.runtime] {
        assert_eq!(mode(path), 0o700, "{}", path.display());
    }
    assert_eq!(folders.prepare().unwrap(), [], "again, now that they exist");
}

#[test]
fn files_are_made_private() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("key");
    open_private(&path).unwrap();
    assert_eq!(mode(&path), 0o600);

    fs::write(&path, "kept").unwrap();
    open_private(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "kept");
}

/// Whoever made it may still have it open, and would read what is written to it.
#[test]
fn a_private_file_that_others_can_open_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("key");
    for wide in [0o640, 0o620, 0o604, 0o602] {
        fs::write(&path, "").unwrap();
        set_mode(&path, wide);
        let error = open_private(&path).unwrap_err().to_string();
        assert!(error.contains("other users"), "{wide:o}: {error}");
    }
    assert!(open_private(root.path()).is_err(), "a folder");
    // Whoever writes to it would wait for ever.
    let pipe = root.path().join("pipe");
    let made = std::process::Command::new("mkfifo")
        .args(["-m", "600"])
        .arg(&pipe)
        .status();
    assert!(made.unwrap().success());
    assert!(open_private(&pipe).is_err(), "a pipe");
}

/// Someone else could point the name at a file of their choice.
#[test]
fn a_link_is_not_opened_as_a_private_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("key");
    std::os::unix::fs::symlink(root.path().join("elsewhere"), &path).unwrap();
    assert!(open_private(&path).is_err());
    assert!(!root.path().join("elsewhere").exists());
}

#[test]
fn what_others_can_open_is_reported_and_left_as_it_is() {
    let root = tempfile::tempdir().unwrap();
    let folders = under(root.path());
    folders.prepare().unwrap();
    let (private, readable) = (folders.data.join("private"), folders.data.join("readable"));
    let group = folders.config.join("config.toml");
    for (path, mode) in [(&private, 0o600), (&readable, 0o604), (&group, 0o620)] {
        fs::write(path, "").unwrap();
        set_mode(path, mode);
    }
    set_mode(&folders.runtime, 0o710);

    let exposed = |path: &Path, mode| Exposed {
        path: path.into(),
        mode,
        is_ours: true,
    };
    let found = folders.prepare().unwrap();
    assert_eq!(
        found,
        [
            exposed(&group, 0o620),
            exposed(&readable, 0o604),
            exposed(&folders.runtime, 0o710),
        ]
    );
    let told = found[0].to_string();
    assert!(
        told.contains("config.toml") && told.contains("620"),
        "{told}"
    );
    assert_eq!(mode(&readable), 0o604);
}

/// What others can write to, they can also fill: with a key of their own, for example.
#[test]
fn a_folder_that_others_can_write_to_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let folders = under(root.path());
    folders.prepare().unwrap();
    for wide in [0o720, 0o702, 0o777] {
        set_mode(&folders.data, wide);
        let error = folders.prepare().unwrap_err();
        assert!(
            matches!(&error, FolderError::Writable(path) if *path == folders.data),
            "{error}"
        );
    }
}

/// Dotfiles are often links. A link's own permissions mean nothing.
#[test]
fn the_file_behind_a_link_is_what_counts() {
    let root = tempfile::tempdir().unwrap();
    let folders = under(root.path());
    folders.prepare().unwrap();
    let dotfile = root.path().join("dotfile");
    fs::write(&dotfile, "").unwrap();
    set_mode(&dotfile, 0o600);
    let link = folders.config.join("config.toml");
    std::os::unix::fs::symlink(&dotfile, &link).unwrap();
    std::os::unix::fs::symlink("nowhere", folders.config.join("old")).unwrap();
    assert_eq!(folders.prepare().unwrap(), []);
    set_mode(&dotfile, 0o666);
    assert_eq!(
        folders.prepare().unwrap(),
        [Exposed {
            path: link,
            mode: 0o666,
            is_ours: true
        }]
    );
}

/// A file's name is not trusted: the line is shown in a terminal.
#[test]
fn an_odd_file_name_is_shown_escaped() {
    let exposed = Exposed {
        path: "/d/a'; \u{1b}[2Jid; '\n".into(),
        mode: 0o644,
        is_ours: true,
    };
    let shown = exposed.to_string();
    assert!(shown.chars().all(|c| !c.is_control()), "{shown:?}");
    assert!(!shown.contains("chmod"), "nothing to paste: {shown}");
}

/// The owner of a folder can replace what is in it.
#[test]
fn a_folder_of_another_user_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let mut folders = under(root.path());
    folders.data = "/".into();
    let error = folders.prepare().unwrap_err();
    assert!(
        matches!(&error, FolderError::NotOurs(path) if path == Path::new("/")),
        "{error}"
    );
}

#[test]
fn a_file_in_the_way_is_an_error_that_names_it() {
    let root = tempfile::tempdir().unwrap();
    let folders = under(root.path());
    fs::create_dir(root.path().join("data")).unwrap();
    fs::write(&folders.data, "").unwrap();
    let error = folders.prepare().unwrap_err().to_string();
    assert!(error.contains("data/bark"), "{error}");
}

/// Its owner can open it whatever its mode is, and can change it.
#[test]
#[cfg_attr(not(target_os = "linux"), ignore = "it takes a file from /proc")]
fn a_file_of_another_user_is_reported_too() {
    let theirs = Path::new("/proc/1/environ");
    let Ok(its) = fs::metadata(theirs) else {
        // Some systems show nobody the processes of others.
        return;
    };
    let own = fs::metadata("/proc/self").unwrap();
    if its.uid() == own.uid() {
        // As in a container, where nobody else has a file.
        return;
    }
    assert_eq!(its.mode() & 0o077, 0, "nobody else can open it by its mode");
    let root = tempfile::tempdir().unwrap();
    let folders = under(root.path());
    folders.prepare().unwrap();
    let link = folders.config.join("config.toml");
    std::os::unix::fs::symlink(theirs, &link).unwrap();
    let found = folders.prepare().unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(
        found[0].to_string(),
        format!("{link:?} belongs to another user (mode 400)")
    );
    let open = Exposed {
        mode: 0o644,
        ..found[0].clone()
    };
    let told = open.to_string();
    assert!(
        told.contains("other users can open") && told.contains("belongs to one of them"),
        "{told}"
    );
}
