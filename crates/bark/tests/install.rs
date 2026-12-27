//! `scripts/install.sh`, which installs a ready-made bark or updates it.

use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use bark_testkit::process::{run, write_program};

const PROGRAMS: [&str; 2] = ["bark", "bark-claude"];

/// A folder with a release, and an empty home folder.
struct Place {
    root: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        let place = Self {
            root: tempfile::tempdir().unwrap(),
        };
        for folder in ["release", "home"] {
            fs::create_dir(place.path(folder)).unwrap();
        }
        let script = bark_testkit::repository().join("scripts/install.sh");
        fs::copy(script, place.path("release/install.sh")).unwrap();
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    /// Instead of bark and bark-claude, scripts that say their version.
    fn release(&self, version: &str) {
        self.release_of(&PROGRAMS, version);
    }

    fn release_of(&self, programs: &[&str], version: &str) {
        let says = format!("#!/bin/sh\necho $(basename $0) {version}\n");
        self.packed(programs, &says);
    }

    fn packed(&self, programs: &[&str], program: &str) {
        let packed = self.path("packed");
        let _ = fs::remove_dir_all(&packed);
        fs::create_dir(&packed).unwrap();
        for name in programs {
            write_program(&packed.join(name), program);
        }
        fs::write(packed.join("LICENSE"), "the license").unwrap();
        self.pack(programs);
    }

    /// The archive with these programs out of the folder `packed`, and its checksum.
    fn pack(&self, programs: &[&str]) {
        let mut tar = Command::new("tar");
        tar.arg("-czf").arg(self.archive());
        tar.arg("-C").arg(self.path("packed"));
        assert!(run(tar.args(programs).arg("LICENSE")).status.success());
        self.sums();
    }

    fn archive(&self) -> PathBuf {
        self.path(&format!("release/bark-{}.tar.gz", target()))
    }

    fn sums(&self) {
        let mut sum = Command::new("sh");
        // As in a release: install.sh is in it too, after the archives.
        let either = "sha256sum bark-* install.sh || shasum -a 256 bark-* install.sh";
        sum.args(["-c", either]).current_dir(self.path("release"));
        fs::write(self.path("release/SHA256SUMS"), run(&mut sum).stdout).unwrap();
    }

    fn install(&self, args: &[&str]) -> Output {
        self.install_with(args, "/usr/bin:/bin:/usr/sbin:/sbin")
    }

    fn install_with(&self, args: &[&str], path: &str) -> Output {
        run(self.installer(path).args(args))
    }

    /// The script, with nothing of our own environment.
    fn installer(&self, path: &str) -> Command {
        let mut command = Command::new("sh");
        command.arg(self.path("release/install.sh"));
        command.env_clear().env("PATH", path);
        command.env("HOME", self.path("home")).stdin(Stdio::null());
        command
    }

    fn installed(&self) -> PathBuf {
        self.path("home/.local/bin/bark")
    }
}

fn target() -> String {
    match std::env::consts::OS {
        "macos" => format!("{}-apple-darwin", std::env::consts::ARCH),
        _ => format!("{}-unknown-linux-musl", std::env::consts::ARCH),
    }
}

fn said(ran: &Output) -> String {
    let all = [ran.stdout.as_slice(), &ran.stderr].concat();
    String::from_utf8(all).unwrap()
}

fn fails(ran: &Output, why: &str) {
    assert!(!ran.status.success(), "{}", said(ran));
    assert!(said(ran).contains(why), "{}", said(ran));
}

#[test]
fn it_installs_and_says_what_comes_next() {
    let place = Place::new();
    place.release("1.0.0");
    let ran = place.install(&[]);
    assert!(ran.status.success(), "{}", said(&ran));
    for name in PROGRAMS {
        let program = place.installed().with_file_name(name);
        let mode = fs::metadata(program).unwrap().permissions();
        assert_eq!(mode.mode() & 0o777, 0o755);
    }
    let said = said(&ran);
    assert!(said.contains("bark 1.0.0"), "{said}");
    assert!(said.contains("bark setup --write"), "{said}");
    assert!(!said.contains("Run this again"), "{said}");
    // It is not in this PATH.
    assert!(said.contains("is not in your PATH"), "{said}");
    let left: Vec<_> = fs::read_dir(place.path("home/.local/bin"))
        .unwrap()
        .collect();
    assert_eq!(left.len(), PROGRAMS.len(), "{left:?}");
}

/// Claude Code's settings name the program by its place, and the old node still runs from it.
#[test]
fn an_update_goes_where_bark_is_and_replaces_the_file() {
    let place = Place::new();
    place.release("2.0.0");
    let folder = place.path("home/.cargo/bin");
    fs::create_dir_all(&folder).unwrap();
    let old = folder.join("bark");
    write_program(&old, "#!/bin/sh\necho bark 1.0.0\n");
    let kept = place.path("kept");
    fs::hard_link(&old, &kept).unwrap();
    let ran = place.install_with(&[], &format!("{}:/usr/bin:/bin", folder.display()));
    assert!(ran.status.success(), "{}", said(&ran));
    assert!(fs::read_to_string(&old).unwrap().contains("2.0.0"));
    assert!(folder.join("bark-claude").exists());
    // Who has the old file open keeps it.
    assert!(fs::read_to_string(kept).unwrap().contains("1.0.0"));
    assert!(!place.installed().exists());
    let said = said(&ran);
    assert!(said.contains("from bark 1.0.0 to bark 2.0.0"), "{said}");
    assert!(said.contains("bark status"), "{said}");
    assert!(!said.contains("is a link"), "{said}");
}

/// Another program may have that name too, in the PATH or where `--to` points.
#[test]
fn another_program_of_that_name_is_not_replaced() {
    let place = Place::new();
    place.release("1.0.0");
    let folder = place.path("other");
    fs::create_dir(&folder).unwrap();
    let other = folder.join("bark");
    for text in [
        "#!/bin/sh\necho Bark TTS 1.0\n",
        "#!/bin/sh\necho bark\n",
        "#!/bin/sh\nexit 1\n",
    ] {
        write_program(&other, text);
        let path = format!("{}:/usr/bin:/bin", folder.display());
        fails(&place.install_with(&[], &path), "another program");
        let to = ["--to", folder.to_str().unwrap()];
        fails(&place.install(&to), "another program");
        assert_eq!(fs::read_to_string(&other).unwrap(), text);
    }
    // It is no program at all.
    fs::set_permissions(&other, fs::Permissions::from_mode(0o644)).unwrap();
    fails(
        &place.install(&["--to", folder.to_str().unwrap()]),
        "another program",
    );
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    assert!(!place.installed().exists());
}

/// Not even bark alone: without the other one no session is woken.
#[test]
fn another_program_with_the_name_of_the_second_one_stops_it_too() {
    let place = Place::new();
    place.release("1.0.0");
    let folder = place.path("other");
    fs::create_dir(&folder).unwrap();
    // The second one is not bark under another name.
    for says in ["something else", "bark 9.9.9"] {
        let text = format!("#!/bin/sh\necho {says}\n");
        write_program(&folder.join("bark-claude"), &text);
        let to = ["--to", folder.to_str().unwrap()];
        fails(&place.install(&to), "bark-claude is another program");
        let left = fs::read_to_string(folder.join("bark-claude")).unwrap();
        assert_eq!(left, text);
    }
    assert!(!folder.join("bark").exists());
}

/// They are replaced one after the other. In between, the folder has new ones and old ones.
/// Where `sh` is busybox, this fails: that one runs its own `mv`, not the one that comes first in `PATH`.
#[test]
fn a_swap_that_stops_half_way_says_what_is_left() {
    // In the order of the swap: bark is last, because it needs the others.
    let order = ["bark-open-code", "bark-claude", "bark"];
    for stops_at in 0..order.len() {
        let place = Place::new();
        place.release_of(&order, "1.0.0");
        assert!(place.install(&[]).status.success());
        place.release_of(&order, "2.0.0");
        let tools = place.path("tools");
        fs::create_dir(&tools).unwrap();
        // Each call leaves a mark, and one of them fails.
        let mv = format!(
            "#!/bin/sh\nn=$(($(ls \"$0\".* 2>/dev/null | wc -l)))\n: > \"$0.$n\"\n\
            [ \"$n\" -ne {stops_at} ] || exit 1\nexec /bin/mv \"$@\"\n"
        );
        write_program(&tools.join("mv"), &mv);
        let ran = place.install_with(&[], &format!("{}:/usr/bin:/bin", tools.display()));
        let said = said(&ran);
        assert!(!ran.status.success(), "{said}");
        let half = "but not the new bark. Run this again";
        match stops_at {
            0 => assert!(
                said.contains("Nothing was installed") && !said.contains(half),
                "{said}"
            ),
            _ => {
                let last = format!("has the new {}, {half}", order[stops_at - 1]);
                assert!(said.contains(&last) && !said.contains("Nothing"), "{said}");
            }
        }
        let folder = place.path("home/.local/bin");
        for (at, name) in order.iter().enumerate() {
            let version = if at < stops_at { "2.0.0" } else { "1.0.0" };
            let there = fs::read_to_string(folder.join(name)).unwrap();
            assert!(there.contains(version), "{name}, stopped at {stops_at}");
        }
        let left = fs::read_dir(&folder).unwrap().count();
        assert_eq!(left, order.len(), "nothing half written stays");
    }
}

#[test]
fn a_folder_with_that_name_stays_as_it_is() {
    let place = Place::new();
    place.release("1.0.0");
    let folder = place.path("folder");
    fs::create_dir(&folder).unwrap();
    fs::create_dir_all(place.path("home/.local/bin")).unwrap();
    symlink(&folder, place.installed()).unwrap();
    fails(&place.install(&[]), "is a folder");
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
}

#[test]
fn it_says_when_another_bark_comes_first() {
    let place = Place::new();
    place.release("2.0.0");
    let first = place.path("first");
    fs::create_dir(&first).unwrap();
    write_program(&first.join("bark"), "#!/bin/sh\necho bark 1.0.0\n");
    let to = place.path("second");
    let path = format!("{}:{}:/usr/bin:/bin", first.display(), to.display());
    let ran = place.install_with(&["--to", to.to_str().unwrap()], &path);
    assert!(ran.status.success(), "{}", said(&ran));
    let runs = format!("`bark` still runs {}", first.join("bark").display());
    assert!(said(&ran).contains(&runs), "{}", said(&ran));
    assert!(!said(&ran).contains("not in your PATH"), "{}", said(&ran));
}

/// Such as with the slash that the Tab key adds, or through a link.
#[test]
fn it_knows_the_folder_by_another_spelling() {
    let place = Place::new();
    place.release("1.0.0");
    let folder = place.path("programs");
    fs::create_dir(&folder).unwrap();
    symlink(&folder, place.path("link")).unwrap();
    let path = format!("{}:/usr/bin:/bin", folder.display());
    let folder = folder.to_str().unwrap();
    let link = place.path("link");
    for to in [
        format!("{folder}/"),
        format!("{folder}/../programs/."),
        link.to_str().unwrap().into(),
    ] {
        let ran = place.install_with(&["--to", &to], &path);
        assert!(ran.status.success(), "{}", said(&ran));
        for wrong in ["not in your PATH", "still runs", "//"] {
            assert!(!said(&ran).contains(wrong), "{to}: {}", said(&ran));
        }
    }
}

/// With `CDPATH`, `cd` looks elsewhere too, and prints where it went. The other two change what `tar` and
/// `grep` print.
#[test]
fn the_shell_settings_of_the_user_do_not_lead_it_astray() {
    let place = Place::new();
    place.release("1.0.0");
    fs::create_dir(place.path("programs")).unwrap();
    let mut command = Command::new("sh");
    command.args(["release/install.sh", "--to", "programs"]);
    command.current_dir(place.root.path()).stdin(Stdio::null());
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin");
    command.env("HOME", place.path("home"));
    command.env("TAR_OPTIONS", "-v");
    command.env("GREP_OPTIONS", "--invert-match");
    let ran = run(command.env("CDPATH", place.root.path()));
    assert!(ran.status.success(), "{}", said(&ran));
    assert!(place.path("programs/bark").exists());
}

#[test]
fn a_folder_that_it_may_not_write_to_is_named() {
    let place = Place::new();
    place.release("1.0.0");
    let to = place.path("locked");
    fs::create_dir(&to).unwrap();
    fs::set_permissions(&to, fs::Permissions::from_mode(0o555)).unwrap();
    fails(
        &place.install(&["--to", to.to_str().unwrap()]),
        "Nothing was installed",
    );
}

#[test]
fn a_changed_archive_is_refused_and_the_old_bark_stays() {
    let place = Place::new();
    place.release("1.0.0");
    assert!(place.install(&[]).status.success());
    let sums = fs::read(place.path("release/SHA256SUMS")).unwrap();
    place.release("6.6.6");
    fs::write(place.path("release/SHA256SUMS"), sums).unwrap();
    fails(&place.install(&[]), "checksum");
    let installed = fs::read_to_string(place.installed()).unwrap();
    assert!(installed.contains("1.0.0"));
}

#[test]
fn without_a_checksum_nothing_is_installed() {
    let place = Place::new();
    place.release("1.0.0");
    let sums = place.path("release/SHA256SUMS");
    fs::write(&sums, "0000  another-file.tar.gz\n").unwrap();
    fails(&place.install(&[]), "checksum");
    fs::remove_file(&sums).unwrap();
    fails(&place.install(&[]), "SHA256SUMS");
    assert!(!place.installed().exists());
}

#[test]
fn a_program_that_does_not_run_here_is_not_installed() {
    let place = Place::new();
    place.packed(&PROGRAMS, "#!/bin/sh\nexit 1\n");
    fails(&place.install(&[]), "does not run");
    assert!(!place.installed().exists());
}

/// The archive says which programs it brings, so that this script also fits an older and a later release.
#[test]
fn an_archive_from_before_the_second_program_brings_bark_alone() {
    let place = Place::new();
    place.release("1.0.0");
    place.pack(&["bark"]);
    let ran = place.install(&[]);
    assert!(ran.status.success(), "{}", said(&ran));
    assert!(place.installed().exists());
    assert!(!place.installed().with_file_name("bark-claude").exists());
}

#[test]
fn a_later_archive_with_one_more_program_brings_that_too() {
    let place = Place::new();
    place.release("1.0.0");
    let packed = place.path("packed");
    fs::copy(packed.join("bark"), packed.join("bark-codex")).unwrap();
    // Not programs of bark: a file in a folder, and one with another kind of name.
    fs::create_dir(packed.join("more")).unwrap();
    for other in ["more/bark-inside", "bark-notes.txt", "barking"] {
        fs::copy(packed.join("LICENSE"), packed.join(other)).unwrap();
    }
    place.pack(&[
        "bark",
        "bark-claude",
        "bark-codex",
        "more",
        "bark-notes.txt",
        "barking",
    ]);
    let ran = place.install(&[]);
    assert!(ran.status.success(), "{}", said(&ran));
    let mut there: Vec<_> = fs::read_dir(place.path("home/.local/bin"))
        .unwrap()
        .map(|it| it.unwrap().file_name().into_string().unwrap())
        .collect();
    there.sort_unstable();
    assert_eq!(there, ["bark", "bark-claude", "bark-codex"]);
}

/// In Turkish, `i` is not between `a` and `z` for `grep`. Only on Linux, where the test can make that language.
#[cfg(target_os = "linux")]
#[test]
fn the_language_of_the_user_drops_no_program() {
    let place = Place::new();
    let programs = ["bark", "bark-claude", "bark-pi"];
    place.release_of(&programs, "1.0.0");
    // The language is made here: with `LOCPATH`, the ones of the computer are not found.
    let languages = place.path("languages");
    fs::create_dir(&languages).unwrap();
    let mut make = Command::new("localedef");
    make.args(["-i", "tr_TR", "-f", "UTF-8"]);
    let _ = make.arg(languages.join("tr_TR.UTF-8")).output();
    // With the `PATH` of the installer, so that the `grep` asked here is the one it runs.
    let path = "/usr/bin:/bin:/usr/sbin:/sbin";
    let turkish = [
        ("PATH", path.into()),
        ("LC_ALL", "tr_TR.UTF-8".into()),
        ("LOCPATH", languages.into_os_string()),
    ];
    // Without the language, the rest would pass and show nothing.
    let letter = place.path("letter");
    fs::write(&letter, "i\n").unwrap();
    let mut grep = Command::new("grep");
    let found = grep
        .args(["-c", "[a-z]"])
        .arg(&letter)
        .envs(turkish.clone());
    assert_eq!(
        String::from_utf8_lossy(&found.output().unwrap().stdout).trim(),
        "0",
        "this test needs `localedef` and the language `tr_TR`: on Debian and Ubuntu, the package `locales`"
    );
    let mut installer = place.installer(path);
    installer.envs(turkish);
    let ran = run(&mut installer);
    assert!(ran.status.success(), "{}", said(&ran));
    for program in programs {
        assert!(
            place.installed().with_file_name(program).exists(),
            "{program}"
        );
    }
}

/// The next run would take it for another program, and refuse every update.
#[test]
fn a_program_in_the_archive_that_says_another_name_is_refused() {
    let place = Place::new();
    let programs = ["bark", "bark-claude", "bark-codex"];
    place.release_of(&programs, "1.0.0");
    let other = "#!/bin/sh\necho codex bridge 1.0.0\n";
    write_program(&place.path("packed/bark-codex"), other);
    place.pack(&programs);
    fails(&place.install(&[]), "does not run");
    assert_eq!(fs::read_dir(place.path("home")).unwrap().count(), 0);
}

#[test]
fn a_name_twice_in_the_archive_is_installed_once() {
    let place = Place::new();
    place.release("1.0.0");
    let twice = "tar -cf all.tar bark bark-claude LICENSE && tar -rf all.tar bark && gzip -c all.tar >\"$1\"";
    let mut pack = Command::new("sh");
    pack.args(["-c", twice, "sh"]).arg(place.archive());
    assert!(run(pack.current_dir(place.path("packed"))).status.success());
    place.sums();
    let ran = place.install(&[]);
    assert!(ran.status.success(), "{}", said(&ran));
    assert!(place.installed().exists());
}

#[test]
fn an_archive_without_bark_is_refused() {
    let place = Place::new();
    place.release("1.0.0");
    place.pack(&["bark-claude"]);
    fails(&place.install(&[]), "has no bark in it");
    assert_eq!(fs::read_dir(place.path("home")).unwrap().count(), 0);
}

/// bark would run, and no session would be woken.
#[test]
fn a_second_program_that_does_not_run_here_stops_it_too() {
    let place = Place::new();
    place.release("1.0.0");
    let packed = place.path("packed");
    write_program(&packed.join("bark-claude"), "#!/bin/sh\nexit 1\n");
    place.pack(&PROGRAMS);
    fails(&place.install(&[]), "does not run");
    assert!(!place.installed().exists());
}

#[test]
fn a_computer_that_it_was_not_built_for_is_named() {
    let place = Place::new();
    place.release("1.0.0");
    fs::remove_file(place.archive()).unwrap();
    fails(&place.install(&[]), &target());
}

#[test]
fn it_can_come_from_another_folder_and_go_to_another() {
    let place = Place::new();
    place.release("1.0.0");
    let moved = place.path("moved to");
    fs::create_dir(&moved).unwrap();
    for file in fs::read_dir(place.path("release")).unwrap() {
        let file = file.unwrap();
        if file.file_name() != "install.sh" {
            fs::rename(file.path(), moved.join(file.file_name())).unwrap();
        }
    }
    let to = place.path("my programs");
    let args = [
        "--from",
        moved.to_str().unwrap(),
        "--to",
        to.to_str().unwrap(),
    ];
    let ran = place.install(&args);
    assert!(ran.status.success(), "{}", said(&ran));
    assert!(to.join("bark").exists());
    assert!(!place.installed().exists());
}

#[test]
fn it_loads_only_over_https_and_knows_its_options() {
    let place = Place::new();
    place.release("1.0.0");
    fails(
        &place.install(&["--from", "http://192.0.2.7/bark"]),
        "https",
    );
    fails(&place.install(&["--form", "x"]), "--form");
    fails(&place.install(&["--to"]), "--to");
    assert!(!place.installed().exists());
}

/// The release 2.0.0, bark 1.0.0 in the folder `real`, and the empty folder `links`, which comes first in the `PATH`
/// that this gives.
fn with_an_old_bark() -> (Place, String) {
    let place = Place::new();
    place.release("2.0.0");
    for folder in ["real", "links"] {
        fs::create_dir(place.path(folder)).unwrap();
    }
    write_program(&place.path("real/bark"), "#!/bin/sh\necho bark 1.0.0\n");
    let path = format!("{}:/usr/bin:/bin", place.path("links").display());
    (place, path)
}

/// A path as the script says it: without links. On a Mac, the folder of a test lies behind one.
fn by_its_real_name(place: &Place, name: &str) -> String {
    let root = fs::canonicalize(place.root.path()).unwrap();
    root.join(name).to_str().unwrap().into()
}

fn is_link(file: &Path) -> bool {
    fs::symlink_metadata(file).unwrap().file_type().is_symlink()
}

fn entries(folder: &Path) -> usize {
    fs::read_dir(folder).unwrap().count()
}

/// The folder `real` has both new programs, and the script named it, by its real name.
fn the_real_folder_is_updated(place: &Place, ran: &Output) {
    let said = said(ran);
    assert!(ran.status.success(), "{said}");
    let real = place.path("real");
    let new = fs::read_to_string(real.join("bark")).unwrap();
    assert!(new.contains("2.0.0"), "{said}");
    assert!(!is_link(&real.join("bark")));
    assert!(real.join("bark-claude").exists(), "{said}");
    assert_eq!(entries(&real), PROGRAMS.len());
    let updated = format!(
        "Updated {} from bark 1.0.0 to bark 2.0.0",
        by_its_real_name(place, "real/bark")
    );
    assert!(said.contains(&updated), "{said}");
    assert!(!place.installed().exists());
}

/// The link is still one, nothing changed in `real`, and the script said what to do.
fn the_link_is_refused(place: &Place, ran: &Output, link: &str, why: &str) {
    fails(ran, why);
    fails(
        ran,
        "Nothing was installed. Remove the link, or name another folder with --to",
    );
    assert!(is_link(&place.path(link)));
    let old = fs::read_to_string(place.path("real/bark")).unwrap();
    assert!(old.contains("1.0.0"));
    assert!(!place.path("real/bark-claude").exists());
}

const NO_FILE: &str = "is a link that leads to no file: to nothing, in a circle, or to what cannot be opened. Nothing was installed";

/// `bark setup` writes the real file into the settings of an agent, so that one has to be the new one. The folder is
/// found through `PATH`, or the user names it, by whatever spelling.
#[test]
fn a_link_to_bark_is_followed_and_stays_a_link() {
    for named in ["", "{links}", "links/", "./links/../links", "{spelled}/"] {
        let (place, path) = with_an_old_bark();
        let link = place.path("links/bark");
        symlink(place.path("real/bark"), &link).unwrap();
        symlink(place.path("links"), place.path("spelled")).unwrap();
        let root = place.root.path().to_str().unwrap();
        let named = named
            .replace("{links}", &format!("{root}/links"))
            .replace("{spelled}", &format!("{root}/spelled"));
        let mut installer = place.installer(&path);
        // A folder without a slash at its start is read from here.
        installer.current_dir(root);
        if !named.is_empty() {
            installer.args(["--to", &named]);
        }
        let ran = run(&mut installer);
        the_real_folder_is_updated(&place, &ran);
        assert!(is_link(&link));
        assert_eq!(entries(&place.path("links")), 1, "the others are not here");
        let said = said(&ran);
        let points = format!(
            "{} is a link to it.",
            by_its_real_name(&place, "links/bark")
        );
        assert!(said.contains(&points), "{named}: {said}");
        for wrong in ["not in your PATH", "still runs", "was left", "//"] {
            assert!(!said.contains(wrong), "{named}: {said}");
        }
    }
}

/// Where a new bark would go, or where the user points. Neither folder is in `PATH`.
#[test]
fn a_link_in_a_folder_outside_of_the_path_is_followed_too() {
    for named in [false, true] {
        let (place, _) = with_an_old_bark();
        let folder = match named {
            true => place.path("links"),
            false => place.path("home/.local/bin"),
        };
        fs::create_dir_all(&folder).unwrap();
        symlink(place.path("real/bark"), folder.join("bark")).unwrap();
        let ran = match named {
            true => place.install(&["--to", folder.to_str().unwrap()]),
            false => place.install(&[]),
        };
        assert!(is_link(&folder.join("bark")));
        // The link in the folder for a new bark is none that was installed.
        fs::remove_file(place.installed()).unwrap_or_default();
        the_real_folder_is_updated(&place, &ran);
        assert_eq!(entries(&folder), usize::from(named));
        let not_found = format!("{} is not in your PATH", by_its_real_name(&place, "real"));
        assert!(said(&ran).contains(&not_found), "{}", said(&ran));
    }
}

/// Not from the folder that the script runs in. And `..` is the folder above the one that the link lies in, not above
/// the link through which `PATH` reaches that folder.
#[test]
fn a_relative_link_is_read_from_its_own_folder() {
    let (place, _) = with_an_old_bark();
    let folder = place.path("deep/links");
    fs::create_dir_all(&folder).unwrap();
    symlink("../../real/bark", folder.join("bark")).unwrap();
    symlink(&folder, place.path("first")).unwrap();
    let path = format!("{}:/usr/bin:/bin", place.path("first").display());
    let ran = place.install_with(&[], &path);
    the_real_folder_is_updated(&place, &ran);
    assert!(is_link(&folder.join("bark")));
    assert_eq!(entries(&folder), 1);
}

#[test]
fn a_chain_of_links_is_followed_to_its_end() {
    let (place, path) = with_an_old_bark();
    let folder = place.path("deep/links");
    fs::create_dir_all(&folder).unwrap();
    symlink(&folder, place.path("through")).unwrap();
    // In the same folder, then to a folder that is reached through a link, then up from there.
    symlink("second", place.path("links/bark")).unwrap();
    symlink(place.path("through/third"), place.path("links/second")).unwrap();
    symlink("../../real/bark", folder.join("third")).unwrap();
    let ran = place.install_with(&[], &path);
    the_real_folder_is_updated(&place, &ran);
    for link in ["links/bark", "links/second", "deep/links/third"] {
        assert!(is_link(&place.path(link)), "{link}");
    }
    assert_eq!(entries(&place.path("links")), 2);
    assert_eq!(entries(&folder), 1);
}

/// The computer follows more of them. The script counts for itself, so that it ends, and says that it gave up.
#[test]
fn twenty_links_are_followed_and_one_more_is_not() {
    for links in [20, 21] {
        let (place, path) = with_an_old_bark();
        let mut from = place.path("links/bark");
        for next in 1..links {
            // Not with the full path: where the temporary folder is behind a link itself, as on a Mac, each
            // of them would count twice, and the computer gives up before the script does.
            symlink(next.to_string(), &from).unwrap();
            from = place.path(&format!("links/{next}"));
        }
        symlink(place.path("real/bark"), &from).unwrap();
        let ran = place.install_with(&[], &path);
        if links == 20 {
            the_real_folder_is_updated(&place, &ran);
        } else {
            let lost = format!(
                "cannot find the file that {} leads to",
                by_its_real_name(&place, "links/bark")
            );
            the_link_is_refused(&place, &ran, "links/bark", &lost);
        }
        assert_eq!(entries(&place.path("links")), links);
    }
}

/// `PATH` does not find such a link, so it is where a new bark would go, or where the user points.
#[test]
fn a_link_that_goes_in_a_circle_is_refused() {
    let (place, _) = with_an_old_bark();
    let links = place.path("links");
    symlink("other", links.join("bark")).unwrap();
    symlink("bark", links.join("other")).unwrap();
    let ran = place.install(&["--to", links.to_str().unwrap()]);
    let circle = format!("{} {NO_FILE}", by_its_real_name(&place, "links/bark"));
    the_link_is_refused(&place, &ran, "links/bark", &circle);
    assert!(is_link(&links.join("other")));
    assert_eq!(entries(&links), 2);
}

#[test]
fn a_link_to_nothing_is_refused_and_nothing_is_made() {
    // The folder is not there, or the folder is there and the file is not.
    for leads in ["gone/bark", "links/bark"] {
        let (place, _) = with_an_old_bark();
        fs::create_dir_all(place.path("home/.local/bin")).unwrap();
        symlink(place.path(leads), place.installed()).unwrap();
        let ran = place.install(&[]);
        let link = by_its_real_name(&place, "home/.local/bin/bark");
        the_link_is_refused(
            &place,
            &ran,
            "home/.local/bin/bark",
            &format!("{link} {NO_FILE}"),
        );
        assert_eq!(entries(&place.path("home/.local/bin")), 1);
        assert!(!place.path("gone").exists());
        assert_eq!(entries(&place.path("links")), 0);
    }
}

/// The script could read each of these as the real bark. The computer cannot open it through the link, so the bark
/// that the user starts would not run.
#[test]
fn a_link_that_the_computer_cannot_open_is_refused() {
    // A slash after a file, a line break after its name, and a folder that nobody may enter.
    for (leads, mode) in [
        ("real/bark/", 0o755),
        ("real/bark\n", 0o755),
        ("real/bark", 0o000),
    ] {
        let (place, _) = with_an_old_bark();
        let links = place.path("links");
        symlink(
            format!("{}/{leads}", place.root.path().display()),
            links.join("bark"),
        )
        .unwrap();
        let real = place.path("real");
        fs::set_permissions(&real, fs::Permissions::from_mode(mode)).unwrap();
        let ran = place.install(&["--to", links.to_str().unwrap()]);
        fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
        let link = by_its_real_name(&place, "links/bark");
        the_link_is_refused(&place, &ran, "links/bark", &format!("{link} {NO_FILE}"));
        assert_eq!(entries(&links), 1);
    }
}

/// The link leads to a file, and the script reads its name without the line break: that is another file.
#[test]
fn a_file_with_a_line_break_in_its_name_is_not_taken_for_bark() {
    let (place, _) = with_an_old_bark();
    let other = place.path("real/bark\n");
    write_program(&other, "#!/bin/sh\necho bark 0.5.0\n");
    symlink(&other, place.path("links/bark")).unwrap();
    let ran = place.install(&["--to", place.path("links").to_str().unwrap()]);
    fs::remove_file(other).unwrap();
    let lost = format!(
        "cannot find the file that {} leads to",
        by_its_real_name(&place, "links/bark")
    );
    the_link_is_refused(&place, &ran, "links/bark", &lost);
}

/// Such as on a computer without `readlink`.
/// Where `sh` is busybox, this fails: that one runs its own `readlink`, not the one that comes first in `PATH`.
#[test]
fn a_link_that_it_cannot_read_is_refused() {
    let (place, path) = with_an_old_bark();
    symlink(place.path("real/bark"), place.path("links/bark")).unwrap();
    let tools = place.path("tools");
    fs::create_dir(&tools).unwrap();
    write_program(&tools.join("readlink"), "#!/bin/sh\nexit 1\n");
    let ran = place.install_with(&[], &format!("{}:{path}", tools.display()));
    let lost = format!(
        "cannot find the file that {} leads to",
        by_its_real_name(&place, "links/bark")
    );
    the_link_is_refused(&place, &ran, "links/bark", &lost);
    assert_eq!(entries(&place.path("links")), 1);
}

#[test]
fn a_real_folder_that_it_may_not_write_to_is_named_and_the_link_stays() {
    let (place, path) = with_an_old_bark();
    let link = place.path("links/bark");
    symlink(place.path("real/bark"), &link).unwrap();
    let real = place.path("real");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o555)).unwrap();
    let ran = place.install_with(&[], &path);
    // So that the folder of the test can be removed.
    fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
    let locked = format!("cannot write to {}.", by_its_real_name(&place, "real"));
    fails(&ran, &locked);
    fails(&ran, "Nothing was installed");
    assert!(is_link(&link));
    assert_eq!(entries(&place.path("links")), 1);
    let old = fs::read_to_string(real.join("bark")).unwrap();
    assert!(old.contains("1.0.0"));
    assert_eq!(entries(&real), 1);
}

/// The new one would lie next to it as `bark`, and the link would go on to the old one.
#[test]
fn a_link_to_a_file_of_another_name_is_refused() {
    let (place, path) = with_an_old_bark();
    let real = place.path("real/bark-1.0.0");
    fs::rename(place.path("real/bark"), &real).unwrap();
    symlink(&real, place.path("links/bark")).unwrap();
    let ran = place.install_with(&[], &path);
    let other = format!(
        "{} is a link to {}, which is not named bark",
        by_its_real_name(&place, "links/bark"),
        by_its_real_name(&place, "real/bark-1.0.0"),
    );
    fails(&ran, &other);
    fails(&ran, "Remove the link, or name another folder with --to");
    assert!(is_link(&place.path("links/bark")));
    assert_eq!(entries(&place.path("links")), 1);
    assert_eq!(entries(&place.path("real")), 1);
}

/// It is still another program, and the script says where that one really is.
#[test]
fn a_link_to_another_program_of_that_name_is_not_replaced() {
    let (place, path) = with_an_old_bark();
    let text = "#!/bin/sh\necho Bark TTS 1.0\n";
    write_program(&place.path("real/bark"), text);
    let link = place.path("links/bark");
    symlink(place.path("real/bark"), &link).unwrap();
    let ran = place.install_with(&["--to", place.path("links").to_str().unwrap()], &path);
    let other = format!(
        "{} is another program",
        by_its_real_name(&place, "real/bark")
    );
    fails(&ran, &other);
    assert!(is_link(&link));
    assert_eq!(fs::read_to_string(place.path("real/bark")).unwrap(), text);
    assert_eq!(entries(&place.path("links")), 1);
    assert_eq!(entries(&place.path("real")), 1);
}

/// The folder of the link is in `PATH`, by another spelling, so nothing has to be added to it. Another bark comes first.
#[test]
fn the_folder_of_the_link_counts_as_in_the_path() {
    let (place, _) = with_an_old_bark();
    symlink(place.path("real/bark"), place.path("links/bark")).unwrap();
    symlink(place.path("links"), place.path("spelled")).unwrap();
    let first = place.path("first");
    fs::create_dir(&first).unwrap();
    write_program(&first.join("bark"), "#!/bin/sh\necho bark 0.9.0\n");
    let path = format!(
        "{}:{}/:/usr/bin:/bin",
        first.display(),
        place.path("spelled").display()
    );
    let ran = place.install_with(&["--to", place.path("links").to_str().unwrap()], &path);
    the_real_folder_is_updated(&place, &ran);
    let said = said(&ran);
    let runs = format!("`bark` still runs {}", first.join("bark").display());
    assert!(said.contains(&runs), "{said}");
    assert!(!said.contains("not in your PATH"), "{said}");
}

/// Nothing is written beside the link. On a Mac, bark looks there first for its other programs.
#[test]
fn a_program_beside_the_link_stays_and_is_named() {
    let (place, path) = with_an_old_bark();
    symlink(place.path("real/bark"), place.path("links/bark")).unwrap();
    let beside = place.path("links/bark-claude");
    let text = "#!/bin/sh\necho bark-claude 1.0.0\n";
    write_program(&beside, text);
    let ran = place.install_with(&[], &path);
    the_real_folder_is_updated(&place, &ran);
    let left = format!(
        "{} was left as it is",
        by_its_real_name(&place, "links/bark-claude")
    );
    assert!(said(&ran).contains(&left), "{}", said(&ran));
    assert!(said(&ran).contains("On a Mac"), "{}", said(&ran));
    assert_eq!(fs::read_to_string(&beside).unwrap(), text);
    assert_eq!(entries(&place.path("links")), 2);
}

/// Who linked both has the new one there too.
#[test]
fn a_link_beside_the_link_to_the_new_program_is_not_named() {
    let (place, path) = with_an_old_bark();
    for program in PROGRAMS {
        let link = place.path("links").join(program);
        symlink(place.path("real").join(program), link).unwrap();
    }
    let ran = place.install_with(&[], &path);
    the_real_folder_is_updated(&place, &ran);
    assert!(!said(&ran).contains("was left"), "{}", said(&ran));
    assert!(is_link(&place.path("links/bark-claude")));
}

/// The installer in the folder `sym`, which is a link to `a/b/work`. There, `../bin` is `a/b/bin` for the computer,
/// and `bin` for the `cd` of a shell that knows by which name it came.
fn from_behind_a_link(place: &Place, args: &[&str]) -> Output {
    fs::create_dir_all(place.path("a/b/work")).unwrap();
    symlink(place.path("a/b/work"), place.path("sym")).unwrap();
    let mut installer = place.installer("/usr/bin:/bin:/usr/sbin:/sbin");
    installer.current_dir(place.path("sym"));
    run(installer.env("PWD", place.path("sym")).args(args))
}

/// One folder is looked at, written to and named: the one that the computer opens.
#[test]
fn a_folder_named_from_behind_a_link_is_one_folder() {
    for another_link in [false, true] {
        let (place, _) = with_an_old_bark();
        for folder in ["a/b/bin", "bin", "other"] {
            fs::create_dir_all(place.path(folder)).unwrap();
        }
        symlink(place.path("real/bark"), place.path("a/b/bin/bark")).unwrap();
        let other = place.path("other/bark");
        write_program(&other, "#!/bin/sh\necho bark 1.0.0\n");
        if another_link {
            symlink(&other, place.path("bin/bark")).unwrap();
        }
        let ran = from_behind_a_link(&place, &["--to", "../bin"]);
        the_real_folder_is_updated(&place, &ran);
        let points = format!(
            "{} is a link to it.",
            by_its_real_name(&place, "a/b/bin/bark")
        );
        assert!(said(&ran).contains(&points), "{}", said(&ran));
        assert!(fs::read_to_string(&other).unwrap().contains("1.0.0"));
        assert_eq!(entries(&place.path("other")), 1);
        assert_eq!(entries(&place.path("bin")), usize::from(another_link));
        assert_eq!(entries(&place.path("a/b/bin")), 1);
    }
}

/// The folder that was looked at for another program is the one that is written to.
#[test]
fn another_program_stays_when_the_folder_is_named_from_behind_a_link() {
    let place = Place::new();
    place.release("1.0.0");
    fs::create_dir(place.path("bin")).unwrap();
    let other = place.path("bin/bark");
    let text = "#!/bin/sh\necho Bark TTS 1.0\n";
    write_program(&other, text);
    let ran = from_behind_a_link(&place, &["--to", "../bin"]);
    assert!(ran.status.success(), "{}", said(&ran));
    assert_eq!(fs::read_to_string(&other).unwrap(), text);
    assert_eq!(entries(&place.path("bin")), 1);
    let installed = format!("as {}.", by_its_real_name(&place, "a/b/bin/bark"));
    assert!(said(&ran).contains(&installed), "{}", said(&ran));
    assert_eq!(entries(&place.path("a/b/bin")), PROGRAMS.len());
}

/// Nor a pipe: it is there, and it is no program.
#[test]
fn a_link_to_what_is_no_file_is_refused() {
    let (place, _) = with_an_old_bark();
    let pipe = place.path("pipe");
    assert!(run(Command::new("mkfifo").arg(&pipe)).status.success());
    symlink(&pipe, place.path("links/bark")).unwrap();
    let ran = place.install(&["--to", place.path("links").to_str().unwrap()]);
    let link = by_its_real_name(&place, "links/bark");
    the_link_is_refused(&place, &ran, "links/bark", &format!("{link} {NO_FILE}"));
}

/// `links/new/..` is the folder `links`, and there is no `new` yet. What lies in `links` counts all the same.
#[test]
fn a_folder_that_is_named_through_one_that_is_not_there_yet_is_looked_at() {
    let (place, _) = with_an_old_bark();
    let to = format!("{}/new/..", place.path("links").display());
    let other = place.path("links/bark");
    let text = "#!/bin/sh\necho Bark TTS 1.0\n";
    write_program(&other, text);
    let another = format!(
        "{} is another program",
        by_its_real_name(&place, "links/bark")
    );
    fails(&place.install(&["--to", &to]), &another);
    assert_eq!(fs::read_to_string(&other).unwrap(), text);
    assert!(!place.path("links/bark-claude").exists());

    let (place, _) = with_an_old_bark();
    let to = format!("{}/new/..", place.path("links").display());
    symlink(place.path("real/bark"), place.path("links/bark")).unwrap();
    let ran = place.install(&["--to", &to]);
    the_real_folder_is_updated(&place, &ran);
    assert!(is_link(&place.path("links/bark")));
}

/// The shell drops a line break at the end of what a program prints, so the folder would be another one.
#[test]
fn a_folder_with_a_line_break_in_its_name_is_refused() {
    let (place, _) = with_an_old_bark();
    let other = place.path("links/bark");
    let text = "#!/bin/sh\necho Bark TTS 1.0\n";
    write_program(&other, text);
    let to = format!("{}\n", place.path("links").display());
    let ran = place.install(&["--to", &to]);
    fails(
        &ran,
        "--to names a folder with a line break. Nothing was installed",
    );
    assert_eq!(fs::read_to_string(&other).unwrap(), text);
    assert_eq!(entries(place.root.path()), 5, "no folder was made");
}

#[test]
fn a_folder_that_cannot_be_opened_is_named() {
    let place = Place::new();
    place.release("1.0.0");
    let locked = place.path("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let ran = place.install(&["--to", locked.to_str().unwrap()]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let named = format!("cannot open {}. Nothing was installed", locked.display());
    fails(&ran, &named);
    assert_eq!(entries(&locked), 0);
}

/// For `cd`, `-` is the folder where the shell was before, and for `mkdir` a name with a dash at its start is an option.
#[test]
fn a_folder_whose_name_starts_with_a_dash_is_a_folder() {
    for to in ["-", "-new"] {
        let place = Place::new();
        place.release("1.0.0");
        let before = place.path("before");
        fs::create_dir(&before).unwrap();
        let mut installer = place.installer("/usr/bin:/bin:/usr/sbin:/sbin");
        installer.current_dir(place.root.path());
        let ran = run(installer.env("OLDPWD", &before).args(["--to", to]));
        assert!(ran.status.success(), "{to}: {}", said(&ran));
        assert_eq!(entries(&place.path(to)), PROGRAMS.len(), "{to}");
        assert_eq!(entries(&before), 0, "{to}");
        let installed = format!("as {}/bark.", by_its_real_name(&place, to));
        assert!(said(&ran).contains(&installed), "{to}: {}", said(&ran));
    }
}
