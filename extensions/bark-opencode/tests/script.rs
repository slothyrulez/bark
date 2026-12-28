//! The two files that OpenCode loads, run by Node.js with a stand-in for what OpenCode gives them. The tests are in the files
//! `*.test.mjs` beside this one, so that `node --test` runs them alone too.

use std::fs;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use bark_testkit::process::output_within;
use rustix::process::{Pid, Signal, kill_process_group};

/// `node --test` has a process for each file, and these have the programs that they start. Where one hangs, all of them end
/// with the test.
struct Group(Pid);

impl Drop for Group {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = kill_process_group(self.0, Signal::KILL);
        }
    }
}

/// For all of them together: they take ten seconds on an idle computer.
const ALL: Duration = Duration::from_secs(100);
/// For each file and each test, in milliseconds. It is over first, so that node says which one hangs.
const EACH: &str = "--test-timeout=80000";

#[test]
fn the_tests_of_the_two_files_pass() {
    // OpenCode brings its own, so there may be none here.
    if Command::new("node").arg("--version").output().is_err() {
        eprintln!("not tried: there is no `node`");
        return;
    }
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let files = fs::read_dir(tests).unwrap().map(|it| it.unwrap().path());
    let files: Vec<_> = files
        .filter(|it| it.to_string_lossy().ends_with(".test.mjs"))
        .collect();
    assert!(!files.is_empty());
    let mut node = Command::new("node");
    // Without the last one it waits for whatever a test that hangs has left open.
    node.args(["--test", "--test-reporter=tap", EACH, "--test-force-exit"]);
    node.args(files);
    node.stdin(Stdio::null()).stdout(Stdio::piped());
    let node = node.stderr(Stdio::piped()).process_group(0).spawn();
    let node = node.unwrap();
    let _group = Group(Pid::from_child(&node));
    let ran = output_within(node, ALL);
    let said = String::from_utf8_lossy(&ran.stdout);
    let has_passed = ran.status.success() && said.contains("\n# fail 0\n");
    assert!(has_passed && !said.contains("\n# pass 0\n"), "{said}");
}
