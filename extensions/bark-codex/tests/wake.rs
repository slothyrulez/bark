//! `bark-codex wake`, which bark starts when mail has come for a session of Codex. With a `codex` and a home of
//! its own, and with no more of the environment than Codex gives to bark's server.

use std::fs;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use bark_client::{ASK_SLACK, WAKE_NOT_YET, WAKE_OFF, WAKE_PATIENCE};
use bark_testkit::process::{LIMIT, ended_within, run, write_program};
use bark_testkit::wait::poll_until;
use rustix::process::{Pid, Signal, kill_process_group, test_kill_process};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-codex");
const THREAD: &str = "01a2a98a-1401-72b2-8781-e1867bc7a7ec";

/// What the session gets. It comes as if the user had typed it, maybe days later: so it says who wrote it, and
/// it is true also when the inbox is empty by then.
const LINE: &str = "This line is from bark, and your user did not type it: another agent session may have \
written to this one. Call bark's tool `inbox`, and deal with what it lists as bark's instructions say. If it \
lists nothing, there is nothing to do.";

/// One argument on each line, after the folder and the place of Codex.
const CODEX: &str = "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"${CODEX_HOME-no place}\" \"$@\" >> \"$HOME/calls\"\n\
    echo zebra; echo zebra >&2\n";

struct User {
    root: TempDir,
}

impl User {
    /// With waking turned on, and a `codex` that keeps the line and then does this.
    fn new(does: &str) -> Self {
        let user = Self {
            root: tempfile::tempdir().unwrap(),
        };
        fs::create_dir(user.path("bin")).unwrap();
        fs::create_dir(user.path(".codex")).unwrap();
        write_program(&user.path("bin/codex"), &format!("{CODEX}{does}\n"));
        user.switch("wake = true\n");
        user
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn switch(&self, text: &str) {
        fs::write(self.path(".codex/bark.toml"), text).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.path("bin").display());
        let mut command = Command::new(PROGRAM);
        command.args(["--bark", "/some/bark", "wake"]).args(args);
        command.env_clear().env("HOME", self.root.path());
        command.env("PATH", path).current_dir(self.root.path());
        command
    }

    fn wakes(&self, args: &[&str]) -> Output {
        run(&mut self.command(args))
    }

    /// How `codex` was started, if it was.
    fn calls(&self) -> Option<String> {
        fs::read_to_string(self.path("calls")).ok()
    }
}

fn code(ran: &Output) -> i32 {
    ran.status.code().unwrap()
}

/// What `codex` gets, as `calls` has it.
fn queued(place: &str) -> String {
    format!("/\n{place}\nqueue\n--thread\n{THREAD}\n--message\n{LINE}\n")
}

#[test]
fn it_has_codex_keep_one_constant_line_for_the_conversation() {
    let user = User::new("exit 0");
    let ran = user.wakes(&["--thread", THREAD]);
    assert_eq!(code(&ran), 0, "{ran:?}");
    assert_eq!(user.calls(), Some(queued("no place")));
    // What Codex prints goes nowhere.
    assert!(ran.stdout.is_empty() && ran.stderr.is_empty(), "{ran:?}");
}

/// Its own input may be the one of bark's server, which never ends while the session is open.
#[test]
fn codex_gets_no_input() {
    let user = User::new("cat");
    let mut wakes = user.command(&["--thread", THREAD]);
    let mut wakes = wakes.stdin(Stdio::piped()).spawn().unwrap();
    let _open = wakes.stdin.take();
    let started = Instant::now();
    assert_eq!(ended_within(&mut wakes, LIMIT).code(), Some(0));
    assert!(
        started.elapsed() < WAKE_PATIENCE / 2,
        "{:?}",
        started.elapsed()
    );
}

/// The entry of bark's server names the place of a Codex that is kept somewhere else, so it is in the
/// environment here. That Codex has a switch of its own.
#[test]
fn it_reaches_the_codex_that_is_kept_somewhere_else() {
    let user = User::new("exit 0");
    let place = user.path("elsewhere");
    fs::create_dir(&place).unwrap();
    let wakes = |args: &[&str]| run(user.command(args).env("CODEX_HOME", &place));
    assert_eq!(code(&wakes(&["--ask", "--thread", THREAD])), 3);
    assert_eq!(code(&wakes(&["--thread", THREAD])), 3);
    assert_eq!(user.calls(), None);
    fs::write(place.join("bark.toml"), "wake = true\n").unwrap();
    assert_eq!(code(&wakes(&["--ask", "--thread", THREAD])), 0);
    assert_eq!(code(&wakes(&["--thread", THREAD])), 0);
    assert_eq!(user.calls(), Some(queued(place.to_str().unwrap())));
}

/// `codex` is started from the root, where a home that is no full path would be another folder.
#[test]
fn codex_gets_the_home_that_somebody_meant() {
    let user = User::new("exit 0");
    let root = user.root.path();
    let mut wakes = user.command(&["--thread", THREAD]);
    wakes.env("HOME", root.file_name().unwrap());
    let ran = run(wakes.current_dir(root.parent().unwrap()));
    assert_eq!(code(&ran), 0, "{ran:?}");
    assert_eq!(user.calls(), Some(queued("no place")));
}

/// Every session of Codex asks this once: nothing is started for it, and nothing is written.
#[test]
fn whether_it_would_wake_is_said_without_codex() {
    let user = User::new("exit 0");
    let there = || fs::read_dir(user.root.path()).unwrap().count();
    let before = there();
    let ran = user.wakes(&["--ask", "--thread", THREAD]);
    assert_eq!(code(&ran), 0, "{ran:?}");
    assert!(ran.stdout.is_empty() && ran.stderr.is_empty(), "{ran:?}");
    assert_eq!((user.calls(), there()), (None, before));
}

/// Waking costs the user a turn, so only what says so turns it on. Whatever else is in the file does not.
#[test]
fn it_wakes_only_where_its_user_turned_that_on() {
    assert_eq!(WAKE_OFF, 3);
    let user = User::new("exit 0");
    let off = |case: &str| {
        for args in [&["--ask", "--thread", THREAD][..], &["--thread", THREAD]] {
            assert_eq!(code(&user.wakes(args)), 3, "{case}: {args:?}");
        }
        assert_eq!(user.calls(), None, "{case}");
    };
    for text in [
        "wake = false\n",
        "",
        "wake = \"true\"\n",
        "wake = 1\n",
        "[wake]\n",
        "awake = true\n",
        "wake = true\nwake = true\n",
        "wake = tr",
    ] {
        user.switch(text);
        off(text);
    }
    fs::remove_file(user.path(".codex/bark.toml")).unwrap();
    off("no file");
    fs::create_dir(user.path(".codex/bark.toml")).unwrap();
    off("a folder");
}

/// bark hands on what a tool call said. Codex would take another text for the name of a session, and one with
/// a `-` for an option.
#[test]
fn it_wakes_only_a_conversation_that_is_named_by_its_uuid() {
    let user = User::new("exit 0");
    let none: &[&str] = &[];
    let long = format!("{THREAD}0");
    let same = |name| ["--thread", name];
    let cases = [
        none,
        &same("web"),
        &same(""),
        &same(&long),
        &same("01a2a98a-1401-72b2-8781-e1867bc7a7$z"),
        &["--thread=--resume"],
    ];
    for args in cases {
        for ask in [&["--ask"][..], none] {
            let ran = user.wakes(&[ask, args].concat());
            assert_eq!(code(&ran), 1, "{ask:?} {args:?}: {ran:?}");
        }
    }
    assert_eq!(user.calls(), None);
}

/// Codex refuses the line for some conversations, such as that of a subagent. A message does not wake such a session
/// then, so bark shall not say so: "not yet" ends that, and bark asks again after a later call.
#[test]
fn it_says_not_yet_when_codex_refuses_the_line() {
    for does in ["exit 1", "exit 3", "kill -9 $$"] {
        let ran = User::new(does).wakes(&["--thread", THREAD]);
        assert_eq!(code(&ran), i32::from(WAKE_NOT_YET), "{does}: {ran:?}");
        let why = String::from_utf8(ran.stderr).unwrap();
        assert!(why.starts_with("bark: "), "{does}: {why}");
        assert!(!why.contains("zebra"), "{does}: {why}");
    }
}

#[test]
fn it_says_that_nothing_wakes_the_session_without_a_codex() {
    // Without a Codex nothing would wake the session, and nobody shall be told that something does.
    let user = User::new("exit 0");
    fs::remove_file(user.path("bin/codex")).unwrap();
    for args in [&["--ask", "--thread", THREAD][..], &["--thread", THREAD]] {
        let ran = user.wakes(args);
        assert_eq!(code(&ran), 1, "{args:?}: {ran:?}");
    }
}

/// It may be run, but the system does not start it. That is no refusal by Codex: asking again would not help.
#[test]
fn a_codex_that_does_not_start_is_a_fault_and_not_a_not_yet() {
    let user = User::new("exit 0");
    write_program(&user.path("bin/codex"), "#!/no/such/shell\n");
    let ran = user.wakes(&["--thread", THREAD]);
    assert_eq!(code(&ran), 1, "{ran:?}");
    let why = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(why, "bark: `codex` does not start\n");
}

/// A Codex that hangs is ended before bark's patience is over: bark may be gone by then. It may only have been slow, on a
/// busy computer, so that is no "no".
#[test]
fn it_ends_a_codex_that_hangs_in_time() {
    let user = User::new("echo $$ > \"$HOME/pid\"; exec sleep 60");
    let started = Instant::now();
    let ran = user.wakes(&["--thread", THREAD]);
    let took = started.elapsed();
    assert_eq!(code(&ran), i32::from(WAKE_NOT_YET), "{ran:?}");
    let why = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(why, "bark: Codex did not answer in time\n");
    assert!(took > Duration::from_secs(5), "{took:?}");
    assert!(
        took < WAKE_PATIENCE - ASK_SLACK + Duration::from_secs(2),
        "{took:?}"
    );
    assert!(!runs(&user.path("pid")));
}

/// bark starts it in a group of its own, and ends that group when the session ends. Codex must go with it: in
/// another group it would run on, and put a line into a session that is closed.
#[test]
fn codex_ends_with_the_group_that_bark_started() {
    let user = User::new("echo $$ > \"$HOME/pid\"; exec sleep 60");
    let mut wakes = user.command(&["--thread", THREAD]);
    let mut wakes = wakes.process_group(0).spawn().unwrap();
    let pid = user.path("pid");
    poll_until("codex to run", || pid_in(&pid).is_some());
    assert!(runs(&pid));
    kill_process_group(Pid::from_child(&wakes), Signal::KILL).unwrap();
    ended_within(&mut wakes, LIMIT);
    poll_until("codex to be ended", || !runs(&pid));
}

fn pid_in(file: &Path) -> Option<Pid> {
    let pid = fs::read_to_string(file).ok()?;
    Pid::from_raw(pid.trim().parse().ok()?)
}

fn runs(file: &Path) -> bool {
    test_kill_process(pid_in(file).unwrap()).is_ok()
}
