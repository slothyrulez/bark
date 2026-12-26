//! `bark service`, against a `systemctl` and a `loginctl` of its own. Never against the real systemd.
#![cfg(target_os = "linux")]

mod place;

use std::fs;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use bark_node::Client;
use bark_testkit::process::{LIMIT, run, write_program};
use bark_testkit::wait::poll_for;
use place::{BARK, Place};
use tempfile::TempDir;

/// Takes over two seconds if the file `late` is there, and cannot restart anything if the file `stuck` is.
/// Notes how it was called and which `XDG_RUNTIME_DIR` it was given, and hangs if the file `hang` is
/// there: until that file is gone, as it is when the test ends, or until the bark that asked is. Or it
/// cannot reach systemd if the file `nobus` is there. `is-enabled` and `is-active` say what the files
/// `enabled` and `active` hold. `start` and `enable --now` start the node as the unit would, or fail if
/// the file `broken` is there. The service is then active, unless the file `taken` says that another
/// node runs, the file `ends` that its node ends at once, or the file `idle` that it starts nothing.
/// `restart` ends the node that this started, and starts another. If the file `limited` is there, none
/// of them starts anything until `reset-failed`. `start` takes two and a half seconds if the file `slow`
/// is there. If the file `busy` is there, `enable --now` says at once that it is done. The service is
/// then in the state that the file holds, and its node starts six seconds later, if the test still runs
/// then. With the file `mute` the service is active and no node ever starts. With the file `hangs`, it
/// hangs from the end of `enable --now` on.
const SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "$HOME/calls"
echo "$XDG_RUNTIME_DIR" > "$HOME/runtime"
while [ -e "$HOME/hang" ] && kill -0 "$PPID" 2>/dev/null; do sleep 0.1; done
[ ! -e "$HOME/late" ] || sleep 2.2
[ ! -e "$HOME/nobus" ] || { echo "Failed to connect to user scope bus" >&2; exit 1; }
case "$2" in
    is-enabled) cat "$HOME/enabled" 2>/dev/null || { echo disabled; exit 1; } ;;
    is-active) cat "$HOME/active" 2>/dev/null || { echo inactive; exit 3; } ;;
    reset-failed) rm -f "$HOME/limited" ;;
    start|enable)
        [ ! -e "$HOME/broken" ] || exit 1
        [ ! -e "$HOME/limited" ] || exit 1
        [ "$2" = start ] || echo enabled > "$HOME/enabled"
    [ "$2" != start ] || [ ! -e "$HOME/slow" ] || sleep 2.5
        [ ! -e "$HOME/idle" ] || exit 0
        [ -e "$HOME/taken" ] || [ -e "$HOME/ends" ] || echo active > "$HOME/active"
        [ ! -e "$HOME/mute" ] || exit 0
        [ ! -e "$HOME/hangs" ] || { touch "$HOME/hang"; exit 0; }
        if [ "$2" = enable ] && [ -e "$HOME/busy" ]; then
            cat "$HOME/busy" > "$HOME/active"
            (sleep 6; [ ! -e "$HOME/busy" ] || { echo active > "$HOME/active"; setsid "$BARK" node --background; }) \
                </dev/null >/dev/null 2>&1 &
            exit 0
        fi
        setsid "$BARK" node --background </dev/null >/dev/null 2>&1 &
        echo $! > "$HOME/node" ;;
    restart)
        [ ! -e "$HOME/stuck" ] || { echo "Job failed" >&2; exit 1; }
        kill "$(cat "$HOME/node")"
        while kill -0 "$(cat "$HOME/node")" 2>/dev/null; do sleep 0.02; done
        setsid "$BARK" node --background </dev/null >/dev/null 2>&1 &
        echo $! > "$HOME/node" ;;
    show)
        echo "MainPID=$(cat "$HOME/node" 2>/dev/null || echo 0)"
        echo "ActiveState=$(cat "$HOME/active" 2>/dev/null || echo inactive)" ;;
    stop) rm -f "$HOME/active" ;;
    disable)
        [ -e "$HOME/enabled" ] || [ -e "$HOME/config/systemd/user/bark.service" ] ||
            { echo "Unit bark.service does not exist" >&2; exit 1; }
        rm -f "$HOME/enabled" "$HOME/active" ;;
esac
"#;

/// Says whether the user lingers: what the file `linger` holds.
const LOGINCTL: &str = r#"#!/bin/sh
cat "$HOME/linger" 2>/dev/null || echo no
"#;

/// The question whether systemd runs a service whose file is gone.
const ASKED: &str = "--user show --property=ActiveState,MainPID bark.service\n";

struct Home {
    place: Place,
    root: TempDir,
}

impl Home {
    fn new() -> Self {
        let home = Self {
            place: Place::new(),
            root: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(home.path("bin")).unwrap();
        for (name, script) in [("systemctl", SYSTEMCTL), ("loginctl", LOGINCTL)] {
            write_program(&home.path("bin").join(name), script);
        }
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn unit(&self) -> PathBuf {
        self.path("config/systemd/user/bark.service")
    }

    /// How `systemctl` was called.
    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BARK);
        command
            .args(args)
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.root.path())
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("BARK", BARK)
            .envs(self.place.environment())
            .stdin(Stdio::null());
        command
    }

    fn works(&self, args: &[&str]) -> String {
        said(run(&mut self.command(args)))
    }
}

fn said(ran: Output) -> String {
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

#[test]
fn it_shows_the_unit_and_changes_nothing() {
    let home = Home::new();
    let shown = home.works(&["service"]);
    let folders = &home.place.folders;
    for line in [
        &format!("ExecStart={BARK} node --background"),
        // All three, so that it does not depend on what systemd sets.
        &format!(
            "Environment=\"BARK_CONFIG_DIR={}\"",
            folders.config.display()
        ),
        &format!("Environment=\"BARK_DATA_DIR={}\"", folders.data.display()),
        &format!(
            "Environment=\"BARK_RUNTIME_DIR={}\"",
            folders.runtime.display()
        ),
        "Type=exec",
        "Restart=on-failure",
        // Another node runs already: no failure, and trying again would not help.
        "SuccessExitStatus=3",
        "RestartPreventExitStatus=3",
        "StartLimitBurst=5",
        "WantedBy=default.target",
        "systemctl --user enable --now bark.service",
    ] {
        assert!(shown.contains(line), "{line}\n{shown}");
    }
    assert!(!shown.contains("WatchdogSec"), "{shown}");
    assert!(!home.unit().exists());
    assert_eq!(home.calls(), ASKED);
}

#[test]
fn it_puts_the_service_in_and_takes_it_out() {
    let home = Home::new();
    let shown = home.works(&["service"]);
    let said = home.works(&["service", "--write"]);
    assert!(said.contains("runs as a service now"), "{said}");
    let unit = fs::read_to_string(home.unit()).unwrap();
    assert!(shown.contains(&unit), "{unit}\n{shown}");
    assert_eq!(
        home.calls(),
        format!(
            "{ASKED}{ASKED}--user daemon-reload\n--user reset-failed bark.service\n--user enable --now bark.service\n"
        )
    );
    let again = home.works(&["service"]);
    assert!(again.contains("runs as a service already"), "{again}");

    fs::remove_file(home.path("calls")).unwrap();
    let said = home.works(&["service", "--remove"]);
    assert!(said.contains("no longer runs as a service"), "{said}");
    assert!(!home.unit().exists());
    assert_eq!(
        home.calls(),
        "--user is-active bark.service\n--user disable --now bark.service\n--user daemon-reload\n"
    );
    fs::remove_file(home.path("calls")).unwrap();
    let said = home.works(&["service", "--remove"]);
    assert!(said.contains("does not run as a service"), "{said}");
    assert_eq!(home.calls(), ASKED);
}

#[test]
fn it_says_that_without_lingering_it_starts_only_at_login() {
    let home = Home::new();
    let said = home.works(&["service"]);
    assert!(said.contains("loginctl enable-linger"), "{said}");
    // A node that a session started could outlive it. This one cannot.
    assert!(said.contains("log out"), "{said}");
    fs::write(home.path("linger"), "yes\n").unwrap();
    let said = home.works(&["service"]);
    assert!(!said.contains("enable-linger"), "{said}");
    // It never runs it by itself.
    home.works(&["service", "--write"]);
    assert!(!home.calls().contains("linger"), "{}", home.calls());
}

#[test]
fn it_says_when_the_unit_names_another_bark() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let unit = fs::read_to_string(home.unit()).unwrap();
    fs::write(home.unit(), unit.replace(BARK, "/elsewhere/bark")).unwrap();
    let said = home.works(&["service"]);
    assert!(said.contains("/elsewhere/bark"), "{said}");
    home.works(&["service", "--write"]);
    assert_eq!(fs::read_to_string(home.unit()).unwrap(), unit);
}

#[tokio::test]
async fn a_node_that_runs_already_is_left_alone_and_named() {
    let home = Home::new();
    let mut node = home.place.node().await;
    fs::write(home.path("taken"), "").unwrap();
    let said = home.works(&["service", "--write"]);
    assert!(said.contains("A node runs already"), "{said}");
    assert!(!said.contains("runs as a service now"), "{said}");
    // How to stop it, so that the service can take over.
    assert!(said.contains("bark restart"), "{said}");
    // Shown again later: the same, and not that a `--write` would change it.
    let shown = home.works(&["service"]);
    assert!(
        shown.contains("A node runs already") && shown.contains("bark restart"),
        "{shown}"
    );
    assert!(!shown.contains("finishes"), "{shown}");
    assert!(node.try_wait().unwrap().is_none());
    node.kill().unwrap();
}

/// The unit is active for a moment, until its node has seen that another one runs.
#[tokio::test]
async fn a_service_that_only_seems_to_run_the_node_is_not_said_to_run_it() {
    let home = Home::new();
    let mut node = home.place.node().await;
    let said = home.works(&["service", "--write"]);
    assert!(home.path("active").exists());
    assert!(!said.contains("runs as a service now"), "{said}");
    assert!(said.contains("A node runs already"), "{said}");
    assert!(node.try_wait().unwrap().is_none());
    node.kill().unwrap();
}

/// systemd runs it on without its file.
#[test]
fn a_service_whose_unit_was_deleted_still_runs_the_node() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::remove_file(home.unit()).unwrap();
    let said = home.works(&["service", "--write"]);
    assert!(said.contains("runs as a service now"), "{said}");
    assert!(!said.contains("A node runs already"), "{said}");
}

/// After too many starts systemd starts it no more for some minutes, also when the reason is gone.
#[tokio::test]
async fn a_service_that_gave_up_says_where_the_reason_is_and_starts_again() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let node = fs::read_to_string(home.path("node")).unwrap();
    assert!(run(Command::new("kill").arg(node.trim())).status.success());
    poll_for("the end of the node", || {
        home.place.nodes().is_empty().then_some(())
    });
    fs::write(home.path("active"), "failed").unwrap();
    fs::write(home.path("limited"), "").unwrap();
    let shows_it = || {
        let said = home.works(&["service"]);
        for part in ["journalctl --user -u bark.service", "bark restart"] {
            assert!(said.contains(part), "{said}");
        }
        assert!(!said.contains("takes over"), "{said}");
    };
    shows_it();
    // A session needed a node, and started one itself.
    let mut node = home.place.node().await;
    shows_it();
    node.kill().unwrap();
    node.wait().unwrap();
    let said = home.works(&["service", "--write"]);
    assert!(said.contains("runs as a service now"), "{said}");
}

/// systemd takes more forms of a unit than bark writes.
#[test]
fn a_unit_that_somebody_edited_is_not_called_missing() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let unit = fs::read_to_string(home.unit()).unwrap();
    fs::write(home.unit(), unit.replace("ExecStart=", "ExecStart = ")).unwrap();
    let said = home.works(&["service"]);
    assert!(!said.contains("missing"), "{said}");
}

/// Also one that is not enabled: systemd does not disable what has neither a file nor a link.
#[test]
fn a_service_whose_unit_was_deleted_is_shown_and_taken_out() {
    for is_enabled in [true, false] {
        let home = Home::new();
        home.works(&["service", "--write"]);
        fs::remove_file(home.unit()).unwrap();
        if !is_enabled {
            fs::remove_file(home.path("enabled")).unwrap();
        }
        let said = home.works(&["service"]);
        assert!(said.contains("is missing"), "{said}");
        let said = home.works(&["service", "--remove"]);
        assert!(said.contains("no longer runs as a service"), "{said}");
        assert!(!home.path("active").exists(), "{}", home.calls());
        assert!(!home.path("enabled").exists(), "{}", home.calls());
    }
}

#[test]
fn a_service_without_its_unit_that_failed_is_none() {
    let home = Home::new();
    fs::write(home.path("active"), "failed").unwrap();
    let said = home.works(&["service", "--remove"]);
    assert!(said.contains("does not run as a service"), "{said}");
}

/// Without the file nobody knows whose it is, and it may be the service of the user's other folders.
#[tokio::test]
async fn a_service_without_its_unit_that_may_be_for_other_folders_is_left_alone() {
    let home = Home::new();
    // The node that a session started for these folders is not the one of the service.
    let _started = home.place.node().await;
    // systemd starts its node again in a moment. Then one runs that is not from these folders.
    for (active, node) in [("activating", "0"), ("active", "1")] {
        fs::write(home.path("active"), active).unwrap();
        fs::write(home.path("node"), node).unwrap();
        let shown = home.works(&["service"]);
        assert!(shown.contains("other folders"), "{shown}");
        assert!(!shown.contains("--write"), "{shown}");
        let ran = run(&mut home.command(&["service", "--write"]));
        let refused = String::from_utf8_lossy(&ran.stderr);
        assert!(refused.contains("other folders"), "{ran:?}");
        assert!(!ran.status.success() && !home.unit().exists(), "{ran:?}");
        let said = home.works(&["service", "--remove"]);
        assert!(said.contains("other folders"), "{said}");
        assert!(
            said.contains("systemctl --user stop bark.service"),
            "{said}"
        );
        assert!(home.path("active").exists(), "{}", home.calls());
    }
}

#[test]
fn it_does_not_say_that_there_is_no_service_when_systemd_does_not_answer() {
    for (file, why) in [("nobus", "user scope bus"), ("hang", "in time")] {
        let home = Home::new();
        fs::write(home.path(file), "").unwrap();
        let ran = run(&mut home.command(&["service", "--remove"]));
        let said = String::from_utf8_lossy(&ran.stderr);
        assert!(!ran.status.success() && said.contains(why), "{ran:?}");
        let shown = home.works(&["service"]);
        assert!(shown.contains("could not ask systemd"), "{shown}");
        assert!(
            shown.contains(why) && !shown.contains("still runs"),
            "{shown}"
        );
    }
}

#[tokio::test]
async fn a_session_starts_the_node_through_the_service() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("enabled"), "enabled\n").unwrap();
    fs::remove_file(home.path("calls")).unwrap();
    home.works(&["start-node"]);
    assert!(Client::connect(&home.place.folders).await.is_ok());
    assert_eq!(
        home.calls(),
        "--user is-enabled bark.service\n--user start bark.service\n"
    );
}

#[tokio::test]
async fn a_session_starts_the_node_itself_if_the_service_does_not() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("enabled"), "enabled\n").unwrap();
    fs::write(home.path("broken"), "").unwrap();
    home.works(&["start-node"]);
    assert!(Client::connect(&home.place.folders).await.is_ok());
}

/// A unit for other folders would start another node, and this one would still find none.
#[tokio::test]
async fn a_session_with_other_folders_never_starts_the_service() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("enabled"), "enabled\n").unwrap();
    let unit = fs::read_to_string(home.unit()).unwrap();
    let data = home.place.folders.data.display().to_string();
    fs::write(home.unit(), unit.replace(&data, "/elsewhere/data")).unwrap();
    fs::remove_file(home.path("calls")).unwrap();
    home.works(&["start-node"]);
    assert!(Client::connect(&home.place.folders).await.is_ok());
    assert_eq!(home.calls(), "");
}

/// After an update to another place, the unit still runs a node for these folders.
#[tokio::test]
async fn a_session_starts_the_service_that_names_another_bark() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("enabled"), "enabled\n").unwrap();
    let unit = fs::read_to_string(home.unit()).unwrap();
    fs::write(home.unit(), unit.replace(BARK, "/elsewhere/bark")).unwrap();
    fs::remove_file(home.path("calls")).unwrap();
    home.works(&["start-node"]);
    assert!(
        home.calls().contains("--user start bark.service"),
        "{}",
        home.calls()
    );
}

/// systemd starts a service in a session of its own already.
#[tokio::test]
async fn the_node_starts_in_the_background_when_it_leads_a_session_already() {
    let place = Place::new();
    let ran = Command::new("setsid")
        .args(["--wait", BARK, "node", "--background"])
        .envs(place.environment())
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let until = std::time::Instant::now() + LIMIT;
    while Client::connect(&place.folders).await.is_err() {
        if std::time::Instant::now() >= until {
            panic!("{:?}", ran.wait_with_output());
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // It ends the node, and with it `setsid`.
    drop(place);
    ran.wait_with_output().unwrap();
}

#[test]
fn it_shows_where_the_unit_goes() {
    let home = Home::new();
    let shown = home.works(&["service"]);
    assert!(
        shown.contains(&home.unit().display().to_string()),
        "{shown}"
    );
}

#[test]
fn it_says_when_systemd_does_not_start_the_node() {
    let home = Home::new();
    let mut command = home.command(&["service", "--write"]);
    // Started, but it ends at once, and systemd says so.
    command.env("BARK", "/bin/true");
    fs::write(home.path("ends"), "").unwrap();
    let ran = run(&mut command);
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let said = String::from_utf8_lossy(&ran.stderr);
    assert!(said.contains("journalctl --user -u bark.service"), "{said}");
}

impl Home {
    fn fails(&self, args: &[&str]) -> String {
        let ran = run(&mut self.command(args));
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        String::from_utf8(ran.stderr).unwrap()
    }

    /// The unit, with `from` in place of `to`.
    fn change(&self, from: &str, to: &str) {
        let unit = fs::read_to_string(self.unit()).unwrap();
        assert!(unit.contains(from), "{unit}");
        fs::write(self.unit(), unit.replace(from, to)).unwrap();
    }
}

/// `enable --now` leaves a service that runs as it is.
#[test]
fn it_says_when_a_running_service_must_be_restarted() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("active"), "active\n").unwrap();
    let said = home.works(&["service", "--write"]);
    assert!(!said.contains("restart"), "{said}");
    home.change(BARK, "/elsewhere/bark");
    let said = home.works(&["service", "--write"]);
    assert!(said.contains("bark restart"), "{said}");
}

/// For example from a shell with the folders of a trial.
#[test]
fn a_service_for_other_folders_is_left_alone() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let data = home.place.folders.data.display().to_string();
    home.change(&data, "/elsewhere/data");
    let before = fs::read_to_string(home.unit()).unwrap();
    let said = home.works(&["service"]);
    assert!(said.contains("/elsewhere/data"), "{said}");
    for args in [&["service", "--write"][..], &["service", "--remove"]] {
        let said = home.fails(args);
        assert!(said.contains("/elsewhere/data"), "{said}");
        assert!(said.contains("nothing changed"), "{said}");
    }
    assert!(home.fails(&["service", "--write"]).contains("--remove"));
    assert_eq!(fs::read_to_string(home.unit()).unwrap(), before);
}

#[test]
fn it_says_that_the_node_stopped_only_if_the_service_ran() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    // It ended since.
    fs::remove_file(home.path("active")).unwrap();
    let said = home.works(&["service", "--remove"]);
    assert!(!said.contains("stopped"), "{said}");
    home.works(&["service", "--write"]);
    fs::write(home.path("active"), "active\n").unwrap();
    let said = home.works(&["service", "--remove"]);
    assert!(said.contains("stopped"), "{said}");
}

#[test]
fn a_line_break_in_a_path_is_refused() {
    let home = Home::new();
    let mut command = home.command(&["service"]);
    command.env("BARK_DATA_DIR", "/x\n[Service]\nExecStartPre=/bin/evil");
    let ran = run(&mut command);
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    assert!(String::from_utf8_lossy(&ran.stderr).contains("line break"));
}

impl Home {
    /// `bark service` as a bark at `program`, with its data in `data`.
    fn shows_as(&self, program: &std::path::Path, data: &std::path::Path) -> Output {
        let mut command = Command::new(program);
        command
            .arg("service")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.path("bin").display()),
            )
            .env("HOME", self.path(""))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .envs(self.place.environment())
            .env("BARK_DATA_DIR", data);
        run(&mut command)
    }
}

/// As `systemd-analyze verify` and a real start read them.
#[test]
fn odd_paths_are_written_as_systemd_reads_them() {
    let home = Home::new();
    let odd = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let place = odd.path().join("a b%$");
    let data = odd.path().join("a b\"%$\\");
    fs::create_dir(&place).unwrap();
    fs::hard_link(BARK, place.join("bark")).unwrap();
    let shown = said(home.shows_as(&place.join("bark"), &data.join("data")));
    let base = odd.path().display();
    let lines = [
        format!(r#"ExecStart="{base}/a b%%$/bark" node --background"#),
        format!(r#"Environment="BARK_DATA_DIR={base}/a b\"%%$\\/data""#),
    ];
    for line in lines {
        assert!(shown.lines().any(|it| it == line), "{line}\n{shown}");
    }
}

/// systemd refuses to start it from there.
#[test]
fn a_program_with_a_quote_or_a_backslash_in_its_path_is_refused() {
    let home = Home::new();
    for name in ["a\"b", "a\\b"] {
        let odd = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        let place = odd.path().join(name);
        fs::create_dir(&place).unwrap();
        fs::hard_link(BARK, place.join("bark")).unwrap();
        let ran = home.shows_as(&place.join("bark"), &home.place.folders.data);
        assert_eq!(ran.status.code(), Some(1), "{ran:?}");
        assert!(String::from_utf8_lossy(&ran.stderr).contains("systemd cannot start"));
    }
}

/// A user bus that hangs must not keep a session from its node.
#[tokio::test]
async fn a_session_starts_the_node_itself_when_systemd_hangs() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("enabled"), "enabled\n").unwrap();
    fs::write(home.path("hang"), "").unwrap();
    let began = std::time::Instant::now();
    home.works(&["start-node"]);
    // It would hang without end. Far below that, also on a busy computer: this run starts a second bark.
    assert!(began.elapsed() < LIMIT, "{:?}", began.elapsed());
    assert!(Client::connect(&home.place.folders).await.is_ok());
}

/// A `--write` that failed half way is not shown as done, and the next one finishes it.
#[test]
fn a_service_that_systemd_does_not_run_is_not_shown_as_running() {
    let home = Home::new();
    fs::write(home.path("broken"), "").unwrap();
    let ran = run(&mut home.command(&["service", "--write"]));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let said = home.works(&["service"]);
    assert!(!said.contains("already"), "{said}");
    assert!(
        said.contains("disabled") && said.contains("bark service --write"),
        "{said}"
    );
    fs::remove_file(home.path("broken")).unwrap();
    home.works(&["service", "--write"]);
    let said = home.works(&["service"]);
    assert!(said.contains("runs as a service already"), "{said}");
    // Enabled, but no node runs: systemd started nothing.
    let home = Home::new();
    fs::write(home.path("idle"), "").unwrap();
    run(&mut home.command(&["service", "--write"]));
    let said = home.works(&["service"]);
    assert!(said.contains("enabled and inactive"), "{said}");
    assert!(
        said.contains("`bark service --write` finishes that"),
        "{said}"
    );
}

/// Some agents start bark without it. Without it, the real `systemctl --user` cannot reach systemd.
#[test]
fn systemctl_gets_the_folder_of_the_user_that_bark_found() {
    let Some(expected) = bark_node::runtime_in(std::path::Path::new("/run/user")) else {
        return;
    };
    for runtime in [None, Some(""), Some("relative")] {
        let home = Home::new();
        let mut command = home.command(&["service", "--write"]);
        command
            .env_remove("XDG_RUNTIME_DIR")
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
        if let Some(runtime) = runtime {
            command.env("XDG_RUNTIME_DIR", runtime);
        }
        said(run(&mut command));
        let given = fs::read_to_string(home.path("runtime")).unwrap();
        assert_eq!(given.trim(), expected.display().to_string(), "{runtime:?}");
    }
}

/// Its node may be slow, but a session must not wait long for it before it starts one itself.
#[tokio::test]
async fn a_session_waits_at_most_three_seconds_for_the_service() {
    // How long a session takes to start its node with no service, on this computer now.
    let plain = Home::new();
    let began = std::time::Instant::now();
    plain.works(&["start-node"]);
    let alone = began.elapsed();
    let home = Home::new();
    // Enabled, but systemd starts nothing.
    fs::write(home.path("idle"), "").unwrap();
    run(&mut home.command(&["service", "--write"]));
    // Three seconds in all, not three for systemd and then three more for its node. The two differ by
    // bark's own three seconds, so this limit cannot be wide: on a very busy computer it may fail.
    fs::write(home.path("slow"), "").unwrap();
    let began = std::time::Instant::now();
    home.works(&["start-node"]);
    let waited = began.elapsed().saturating_sub(alone);
    assert!(
        waited < Duration::from_millis(4500),
        "{waited:?} more than {alone:?}"
    );
    assert!(Client::connect(&home.place.folders).await.is_ok());
}

/// What `bark service` says, in each state that systemd can report about a unit that is written.
#[test]
fn it_says_what_systemd_does_with_the_unit() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let shown = |enabled: &str, active: &str| {
        fs::write(home.path("enabled"), format!("{enabled}\n")).unwrap();
        fs::write(home.path("active"), format!("{active}\n")).unwrap();
        home.works(&["service"])
    };
    let said = shown("enabled", "active");
    assert!(said.contains("runs as a service already"), "{said}");
    // The two seconds before systemd starts it again.
    let said = shown("enabled", "activating");
    assert!(said.contains("starts its node again"), "{said}");
    // Once started, the node writes its errors to its log; the journal has what came before.
    assert!(
        said.contains("journalctl") && said.contains("node.log"),
        "{said}"
    );
    assert!(!said.contains("finishes"), "{said}");
    // It runs, but would not start again after a login.
    let said = shown("disabled", "active");
    assert!(
        said.contains("systemd runs it") && said.contains("disabled"),
        "{said}"
    );
    assert!(
        said.contains("`bark service --write` finishes that"),
        "{said}"
    );
}

/// Its answer may be anything but a state. The service may well run.
#[test]
fn it_says_once_when_systemd_cannot_be_asked() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("nobus"), "").unwrap();
    let said = home.works(&["service"]);
    assert_eq!(said.matches("Failed to connect").count(), 1, "{said}");
    assert!(said.contains("could not ask systemd"), "{said}");
    assert!(!said.contains("finishes"), "{said}");
}

/// Showing is never held up long by a user bus that hangs.
#[test]
fn showing_waits_for_systemd_only_a_moment() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("hang"), "").unwrap();
    let began = std::time::Instant::now();
    let said = home.works(&["service"]);
    // It would hang without end. Far below that, also on a busy computer.
    assert!(began.elapsed() < LIMIT, "{:?}", began.elapsed());
    assert!(
        said.contains("could not ask systemd") && said.contains("in time"),
        "{said}"
    );
}

#[test]
fn restart_leaves_a_service_to_systemd() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let before = home.place.the_node();
    let said = home.works(&["restart"]);
    assert!(said.starts_with("The node was restarted"), "{said}");
    assert_ne!(home.place.the_node(), before);
    // It may ask for a start after that, if the new node cannot be reached yet.
    let calls = home.calls();
    assert!(calls.contains("--user restart bark.service\n"), "{calls}");
}

/// The node of a session gives way to the service.
#[test]
fn restart_hands_over_to_a_service_that_waits() {
    let home = Home::new();
    home.works(&["start-node"]);
    fs::write(home.path("taken"), "").unwrap();
    let said = home.works(&["service", "--write"]);
    assert!(said.contains("bark restart"), "{said}");
    fs::remove_file(home.path("taken")).unwrap();
    let before = home.place.the_node();
    // After too many starts, systemd starts nothing for some minutes.
    fs::write(home.path("limited"), "").unwrap();
    let said = home.works(&["restart"]);
    assert!(!said.contains("bark service"), "{said}");
    assert_ne!(home.place.the_node(), before);
    let calls = home.calls();
    assert!(calls.contains("--user start bark.service\n"), "{calls}");
    let own = fs::read_to_string(home.path("node")).unwrap();
    assert_eq!(
        own.trim(),
        home.place.the_node().as_raw_nonzero().to_string()
    );
}

#[test]
fn restart_says_when_the_service_does_not_run_the_node() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::remove_file(home.path("active")).unwrap();
    fs::write(home.path("broken"), "").unwrap();
    let said = home.works(&["restart"]);
    assert!(said.starts_with("The node was restarted"), "{said}");
    assert!(said.contains("The service does not run it."), "{said}");
    assert!(said.contains("journalctl --user -u bark.service"), "{said}");
}

/// Only systemd may have the keys, and then no other node would start.
#[test]
fn restart_changes_nothing_when_systemd_does_not_answer() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let before = home.place.the_node();
    for silent in ["hang", "nobus"] {
        fs::write(home.path(silent), "").unwrap();
        let ran = run(&mut home.command(&["restart"]));
        let said = String::from_utf8(ran.stderr).unwrap();
        assert!(!ran.status.success(), "{said}");
        assert!(said.contains("so nothing changed"), "{said}");
        // How to go on without it.
        let stop = format!("`kill {}`", before.as_raw_nonzero());
        assert!(said.contains(&stop), "{said}");
        assert_eq!(home.place.the_node(), before);
        fs::remove_file(home.path(silent)).unwrap();
    }
}

/// The service is in `state`, and its node answers only after six seconds.
fn writing_waits_while_the_service_is(state: &str) {
    let home = Home::new();
    fs::write(home.path("busy"), state).unwrap();
    let said = home.works(&["service", "--write"]);
    assert!(said.starts_with("The node runs as a service now"), "{said}");
    // Not only said: a node answers at this moment.
    let node = UnixStream::connect(home.place.folders.socket());
    assert!(node.is_ok(), "{node:?}");
    home.place.the_node();
}

/// A busy computer: systemd has started the unit, and the node takes its time until it answers.
#[test]
fn writing_waits_for_a_node_that_starts_slowly() {
    writing_waits_while_the_service_is("active");
}

/// Its node ended at the first start, and systemd starts it again after a pause.
#[test]
fn writing_waits_for_a_node_that_systemd_starts_again() {
    writing_waits_while_the_service_is("activating");
}

/// Not for ever, also when the service stays active, or goes round between starting and ending.
#[test]
fn writing_gives_up_after_twenty_seconds_on_a_service_whose_node_never_answers() {
    let home = Home::new();
    fs::write(home.path("mute"), "").unwrap();
    let began = Instant::now();
    let said = home.fails(&["service", "--write"]);
    assert!(began.elapsed() >= Duration::from_secs(20), "{said}");
    let parts = [
        "The service was started, but its node does not answer yet",
        "journalctl --user -u bark.service",
    ];
    for part in parts {
        assert!(said.contains(part), "{said}");
    }
    assert!(!said.contains("did not start"), "{said}");
}

/// systemd may stop answering. Each question to it has a limit, so this ends long before the twenty seconds.
#[test]
fn writing_ends_when_systemd_answers_no_more() {
    let home = Home::new();
    fs::write(home.path("hangs"), "").unwrap();
    let began = Instant::now();
    let said = home.fails(&["service", "--write"]);
    assert!(began.elapsed() < Duration::from_secs(18), "{said}");
    assert!(said.contains("its node does not answer yet"), "{said}");
}

/// A busy computer. The service still gets its node.
#[test]
fn restart_waits_for_a_slow_systemd() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    fs::write(home.path("late"), "").unwrap();
    let said = home.works(&["restart"]);
    assert!(said.starts_with("The node was restarted"), "{said}");
    let calls = home.calls();
    assert!(calls.contains("--user restart bark.service\n"), "{calls}");
}

/// The node still runs then, or systemd is about to start the next one.
#[test]
fn restart_leaves_the_node_when_systemd_cannot_restart_it() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let before = home.place.the_node();
    fs::write(home.path("stuck"), "").unwrap();
    let ran = run(&mut home.command(&["restart"]));
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(!ran.status.success(), "{said}");
    assert!(
        said.contains("systemd has not restarted the node"),
        "{said}"
    );
    assert_eq!(home.place.the_node(), before);
}

/// Then they are in none of the folders.
#[test]
fn restart_asks_for_no_keys_that_systemd_has() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let before = home.place.the_node();
    let credentials = home.path("credentials");
    fs::create_dir(&credentials).unwrap();
    let config = &home.place.folders.config;
    for (file, name) in [
        ("store.key", "bark-key"),
        ("signing.key", "bark-signing-key"),
    ] {
        fs::rename(config.join(file), credentials.join(name)).unwrap();
    }
    // The node that `systemctl` starts here has them from this.
    let mut restart = home.command(&["restart"]);
    said(run(restart.env("CREDENTIALS_DIRECTORY", &credentials)));
    assert_ne!(home.place.the_node(), before);
}

/// `systemctl` and `loginctl` are taken from a part of the `PATH` that is a full path, and never from the folder
/// where somebody stands: that may be the repository of somebody else.
#[test]
fn neither_program_is_taken_from_the_folder_where_somebody_stands() {
    let home = Home::new();
    let here = home.path("project");
    fs::create_dir_all(here.join("sub")).unwrap();
    let started = home.path("started");
    let planted = format!("#!/bin/sh\necho \"$0\" >> '{}'\n", started.display());
    for name in ["systemctl", "loginctl", "sub/systemctl", "sub/loginctl"] {
        write_program(&here.join(name), &planted);
    }
    for part in ["", ".", "sub"] {
        for args in [["service", "--write"], ["service", "--remove"]] {
            let mut command = home.command(&args);
            let path = format!("{part}:{}:/usr/bin:/bin", home.path("bin").display());
            said(run(command.current_dir(&here).env("PATH", path)));
            assert!(!started.exists(), "{part:?}: {:?}", fs::read(&started));
        }
    }
    assert!(home.calls().contains("--user enable --now bark.service"));

    // Without another one there is none.
    let mut command = home.command(&["service", "--write"]);
    let ran = run(command.current_dir(&here).env("PATH", ":.:sub"));
    assert_eq!(ran.status.code(), Some(1), "{ran:?}");
    let why = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(
        why,
        "bark: systemctl is missing: bark service needs systemd\n"
    );
    assert!(!started.exists());
}

/// Whoever starts bark without any `PATH` still has a systemd. The system looks in these two folders then, and bark
/// did too, before it looked by itself. This asks the real one, if there is one, only how things stand, and with a
/// place for its socket where there is none.
#[test]
fn without_a_path_systemd_is_found_where_the_system_looks() {
    let home = Home::new();
    home.works(&["service", "--write"]);
    let asks = |path: Option<&str>| {
        let mut command = home.command(&["service"]);
        command
            .env("XDG_RUNTIME_DIR", home.root.path())
            .env_remove("DBUS_SESSION_BUS_ADDRESS");
        match path {
            Some(path) => command.env("PATH", path),
            None => command.env_remove("PATH"),
        };
        let ran = run(&mut command);
        (
            ran.status.code(),
            String::from_utf8([ran.stdout, ran.stderr].concat()).unwrap(),
        )
    };
    assert_eq!(asks(None), asks(Some("/usr/bin:/bin")));
    // One that names nothing is not the same: it was set so.
    let (code, said) = asks(Some(""));
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("systemctl is missing"), "{said}");
}

/// The unit is written to a new file first. What lies at that name already, such as a link that somebody made or
/// the rest of a write that stopped, is not written through and not left.
#[test]
fn a_link_at_the_name_of_the_new_unit_is_not_followed() {
    let home = Home::new();
    let folder = home.unit().parent().unwrap().to_owned();
    fs::create_dir_all(&folder).unwrap();
    let (new, precious) = (folder.join("bark.service.new"), home.path("precious"));
    fs::write(&precious, "precious").unwrap();
    std::os::unix::fs::symlink(&precious, &new).unwrap();
    home.works(&["service", "--write"]);
    assert_eq!(fs::read_to_string(&precious).unwrap(), "precious");
    assert!(!home.unit().is_symlink());
    let unit = fs::read_to_string(home.unit()).unwrap();
    assert!(unit.contains("ExecStart="), "{unit}");
    assert!(!new.exists() && !new.is_symlink());

    fs::remove_file(home.unit()).unwrap();
    fs::write(&new, "half").unwrap();
    home.works(&["service", "--write"]);
    assert_eq!(fs::read_to_string(home.unit()).unwrap(), unit);
    assert!(!new.exists());
}

/// A folder may have any name, and a unit may be of somebody else. Neither reaches the terminal as a code.
#[test]
fn what_a_terminal_does_not_show_is_written_out_in_paths() {
    let home = Home::new();
    let config = home.path("config\u{1b}[2J");
    let ends = |args: &[&str]| {
        let ran = run(home.command(args).env("XDG_CONFIG_HOME", &config));
        let said = String::from_utf8([ran.stdout, ran.stderr].concat()).unwrap();
        assert!(!said.contains('\u{1b}'), "{args:?}: {said:?}");
        said
    };
    let written_out = r"/config\u{1b}[2J/systemd/user/bark.service";
    let show = &["service"][..];
    assert!(ends(show).contains(written_out));
    ends(&["service", "--write"]);
    assert!(ends(show).contains(written_out));
    // Another program, then other folders.
    let unit = config.join("systemd/user/bark.service");
    let own = fs::read_to_string(&unit).unwrap();
    let line = |start: &str| own.lines().find(|line| line.starts_with(start)).unwrap();
    let program = own.replace(
        line("ExecStart="),
        "ExecStart=/old\u{1b}[2J/bark node --background",
    );
    fs::write(&unit, program).unwrap();
    assert!(ends(show).contains(r"runs '/old\u{1b}[2J/bark' now."));
    let data = line("Environment=\"BARK_DATA_DIR=");
    let others = own.replace(data, "Environment=\"BARK_DATA_DIR=/old\u{1b}[2J\"");
    fs::write(&unit, others).unwrap();
    for args in [show, &["service", "--write"], &["service", "--remove"]] {
        assert!(ends(args).contains(r"for other folders: '/old\u{1b}[2J'"));
    }
    fs::write(&unit, own).unwrap();

    // Nor what systemd says, which repeats what files hold.
    let systemctl = home.path("bin/systemctl");
    let works = fs::read_to_string(&systemctl).unwrap();
    write_program(
        &systemctl,
        "#!/bin/sh\nprintf 'no \\033[2J\\nmore\\n' >&2\nexit 1\n",
    );
    for args in [show, &["service", "--write"]] {
        let said = ends(args);
        let led_in = " failed. systemctl said:\n    no \\u{1b}[2J\n    more\n";
        assert!(said.contains(led_in), "{args:?}: {said}");
    }
    write_program(&systemctl, "#!/bin/sh\nexit 1\n");
    let silent = "`systemctl --user is-enabled bark.service` failed and gave no reason\n";
    assert!(ends(show).contains(silent));
    write_program(&systemctl, &works);
    ends(&["service", "--remove"]);
}
