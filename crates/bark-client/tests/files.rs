//! What an extension reads of its agent program's files, and how it knows a file under two names.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::channel;
use std::time::Duration;

use bark_client::{NotRead, read_file, same_file, same_program};

/// The settings of an agent program may name bark through a link, and bark knows itself by the real file, or
/// the other way round. Only full paths say which file is meant.
///
/// A second name of the file is another place: what lies next to it is not what lies next to the first, and
/// bark needs its extensions beside it.
#[test]
fn two_paths_are_one_file_through_a_link_and_not_by_a_second_name() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let bark = folder.join("bark");
    fs::write(&bark, "one").unwrap();
    fs::create_dir(folder.join("bin")).unwrap();
    let link = folder.join("bin/bark");
    symlink(&bark, &link).unwrap();
    let again = folder.join("link-to-the-link");
    symlink(&link, &again).unwrap();
    let second = folder.join("second-name");
    fs::hard_link(&bark, &second).unwrap();
    let through = folder.join("bin/../bark");
    symlink(folder, folder.join("bin/home")).unwrap();
    let by_folder = folder.join("bin/home/bark");
    for (one, other) in [
        (&bark, &bark),
        (&bark, &link),
        (&link, &bark),
        (&again, &bark),
        (&again, &link),
        (&through, &bark),
        (&by_folder, &bark),
        (&by_folder, &again),
        (&second, &second),
    ] {
        assert!(same_file(one, other), "{one:?} {other:?}");
    }

    let slash = |path: &Path| PathBuf::from(format!("{}/", path.display()));
    let dot = |path: &Path| PathBuf::from(format!("{}/.", path.display()));
    // A file with the same content is another file.
    let copy = folder.join("copy");
    fs::copy(&bark, &copy).unwrap();
    // A link to nothing, and what is not there, are no file at all: not even the same as themselves.
    let nowhere = folder.join("nowhere");
    let dangling = folder.join("dangling");
    symlink(&nowhere, &dangling).unwrap();
    let other_dangling = folder.join("other-dangling");
    symlink(&nowhere, &other_dangling).unwrap();
    for (one, other) in [
        (&second, &bark),
        (&bark, &second),
        (&second, &again),
        (&bark, &copy),
        (&link, &copy),
        (&bark, &nowhere),
        (&nowhere, &bark),
        (&nowhere, &nowhere),
        (&dangling, &bark),
        (&dangling, &dangling),
        (&dangling, &other_dangling),
        (&bark, &folder.to_path_buf()),
        // No program starts by these. Linux finds nothing there, but a Mac finds the file. With a folder, each
        // system finds one, so that is how either of them shows it.
        (&slash(&bark), &bark),
        (&dot(&bark), &bark),
        (&slash(folder), &folder.to_path_buf()),
        (&dot(folder), &folder.to_path_buf()),
        (&folder.to_path_buf(), &slash(folder)),
    ] {
        assert!(!same_file(one, other), "{one:?} {other:?}");
    }
}

/// For a report: an entry names the bark that asks if it has the same text, or if both lead to one file
/// through links. The text also counts where there is no file to look at, and for a path that is not full.
#[test]
fn an_entry_names_the_program_that_asks_by_its_text_or_by_its_file() {
    let folder = tempfile::tempdir().unwrap();
    let path = |name: &str| {
        folder
            .path()
            .join(name)
            .into_os_string()
            .into_string()
            .unwrap()
    };
    let (bark, link, copy) = (path("bark"), path("link"), path("copy"));
    let (nowhere, dangling, second) = (path("nowhere"), path("dangling"), path("second"));
    fs::write(&bark, "one").unwrap();
    symlink(&bark, &link).unwrap();
    fs::hard_link(&bark, &second).unwrap();
    fs::copy(&bark, &copy).unwrap();
    symlink(&nowhere, &dangling).unwrap();
    for (named, asks) in [
        (&bark, &bark),
        (&link, &bark),
        (&bark, &link),
        (&nowhere, &nowhere),
        (&dangling, &dangling),
        (&"bin/bark".to_owned(), &"bin/bark".to_owned()),
    ] {
        assert!(same_program(named, asks), "{named} {asks}");
    }
    for (named, asks) in [
        (&copy, &bark),
        (&second, &bark),
        (&bark, &second),
        (&nowhere, &bark),
        (&bark, &nowhere),
        (&dangling, &nowhere),
        (&dangling, &bark),
        // Other texts for one place are not one text, and no file is looked for from here.
        (&"Cargo.toml".to_owned(), &"./Cargo.toml".to_owned()),
        (&format!("{bark}/"), &bark),
    ] {
        assert!(!same_program(named, asks), "{named} {asks}");
    }
}

/// A path that is not full would be looked for from the folder of the extension, and the agent program starts
/// bark from its own.
#[test]
fn a_path_that_is_not_full_names_no_file() {
    let here = std::env::current_dir().unwrap();
    let name = "Cargo.toml";
    let full = here.join(name);
    assert!(full.is_file());
    assert!(same_file(&full, &full));
    for short in [name.to_owned(), format!("./{name}")] {
        let short = Path::new(&short);
        assert!(short.is_file());
        assert!(!same_file(short, &full), "{short:?}");
        assert!(!same_file(&full, short), "{short:?}");
        assert!(!same_file(short, short), "{short:?}");
    }
}

/// A file may hold more than it says: one that grows while it is read, and the files that Linux makes up
/// when they are read, which say that they are empty. Then too, never its start.
#[cfg(target_os = "linux")]
#[test]
fn a_file_that_holds_more_than_it_says_is_not_cut() {
    let file = Path::new("/proc/self/status");
    let says = fs::metadata(file).unwrap();
    assert!(says.is_file());
    assert_eq!(says.len(), 0);
    let holds = fs::read(file).unwrap().len();
    assert!(holds > 100, "{holds}");
    for most in [0, 1, 100] {
        assert!(
            matches!(read_file(file, most), Err(NotRead::TooLong)),
            "{most}"
        );
    }
    let whole = read_file(file, 1 << 20).unwrap().unwrap();
    assert!(whole.starts_with(b"Name:"), "{whole:?}");
    assert!(whole.len() > 100, "{}", whole.len());
}

#[test]
fn a_file_is_read_whole_or_not_at_all() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let file = folder.join("settings.json");
    fs::write(&file, "0123456789").unwrap();
    assert_eq!(read_file(&file, 10).unwrap().unwrap(), b"0123456789");
    assert_eq!(read_file(&file, 1 << 20).unwrap().unwrap(), b"0123456789");
    // Never the start of it: whoever writes the file back would write less than was there.
    assert!(matches!(read_file(&file, 9), Err(NotRead::TooLong)));
    assert!(matches!(read_file(&file, 0), Err(NotRead::TooLong)));
    // Through a link, as a user may keep the file elsewhere.
    let link = folder.join("link");
    symlink(&file, &link).unwrap();
    assert_eq!(read_file(&link, 10).unwrap().unwrap(), b"0123456789");
    assert!(matches!(read_file(&link, 9), Err(NotRead::TooLong)));

    fs::write(&file, "").unwrap();
    assert_eq!(read_file(&file, 0).unwrap().unwrap(), b"");

    // No file is not an error. A link to nothing is one: something was meant to be there.
    assert!(read_file(&folder.join("nowhere"), 10).unwrap().is_none());
    let dangling = folder.join("dangling");
    symlink(folder.join("nowhere"), &dangling).unwrap();
    let Err(NotRead::Failed(error)) = read_file(&dangling, 10) else {
        panic!("a link to nothing was read");
    };
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);

    // As root, everything can be read.
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&file).is_err() {
        let Err(NotRead::Failed(error)) = read_file(&file, 10) else {
            panic!("a file that may not be read was read");
        };
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    }
}

/// A pipe under the name of a settings file never ends, and neither does `/dev/zero` behind a link. Nothing
/// that reads such a file may wait: `bark report` asks, and a report must come.
#[test]
fn what_is_no_file_is_not_read_and_nothing_waits() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().to_path_buf();
    let pipe = folder.join("pipe");
    assert!(
        Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let to_pipe = folder.join("to-pipe");
    symlink(&pipe, &to_pipe).unwrap();
    let endless = folder.join("endless");
    symlink("/dev/zero", &endless).unwrap();
    // A socket cannot even be opened.
    let socket = folder.join("socket");
    let _listens = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    for path in [pipe, to_pipe, endless, socket, folder.clone()] {
        let (done, waits) = channel();
        let read = path.clone();
        std::thread::spawn(move || done.send(read_file(&read, 1 << 20)));
        let answer = waits.recv_timeout(Duration::from_secs(10));
        assert!(
            matches!(answer, Ok(Err(NotRead::NotAFile))),
            "{path:?}: {answer:?}"
        );
    }
}

/// What is under a name may change between a look at it and its opening: an agent program writes its files
/// anew, and somebody may put a pipe there. So the file is looked at when it is open, and it is opened
/// without waiting: nothing here hangs, whatever is under the name at that moment.
#[test]
fn a_pipe_that_takes_the_place_of_a_file_meanwhile_holds_up_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().to_path_buf();
    let (name, file, pipe) = (
        folder.join("name"),
        folder.join("file"),
        folder.join("pipe"),
    );
    fs::write(&file, "0123456789").unwrap();
    let made = Command::new("mkfifo").arg(&pipe).status().unwrap();
    assert!(made.success());
    symlink(&file, &name).unwrap();
    let (stop, stopped) = channel::<()>();
    let swaps = {
        let (folder, name) = (folder.clone(), name.clone());
        std::thread::spawn(move || {
            // A link that is put in place whole: the name always leads to one of the two.
            let next = folder.join("next");
            for to in [&pipe, &file].into_iter().cycle() {
                if stopped.try_recv() != Err(std::sync::mpsc::TryRecvError::Empty) {
                    break;
                }
                let _ = fs::remove_file(&next);
                symlink(to, &next).unwrap();
                fs::rename(&next, &name).unwrap();
            }
        })
    };
    let (done, waits) = channel();
    let reads = std::thread::spawn(move || {
        for _ in 0..20_000 {
            match read_file(&name, 1 << 20) {
                Ok(Some(text)) => assert_eq!(text, b"0123456789"),
                Err(NotRead::NotAFile) => {}
                // A Mac was seen to say so for some of these openings, probably where the link is replaced
                // while the system follows it. Nothing wrong was read then, and nothing waited.
                Err(NotRead::Failed(error))
                    if cfg!(target_os = "macos") && error.kind() == ErrorKind::InvalidInput => {}
                other => panic!("{other:?}"),
            }
        }
        let _ = done.send(());
    });
    let read = waits.recv_timeout(Duration::from_secs(60));
    drop(stop);
    swaps.join().unwrap();
    assert!(read.is_ok(), "it waits for a pipe");
    reads.join().unwrap();
}
