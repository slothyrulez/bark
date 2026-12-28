//! The two files that OpenCode loads, run by Node.js with a stand-in for what OpenCode gives them. The tests are in the files
//! `*.test.mjs` beside this one, so that `node --test` runs them alone too.

use std::fs;
use std::path::Path;
use std::process::Command;

use bark_testkit::process::run;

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
    node.args(["--test", "--test-reporter=tap"]).args(files);
    let ran = run(&mut node);
    let said = String::from_utf8_lossy(&ran.stdout);
    let has_passed = ran.status.success() && said.contains("\n# fail 0\n");
    assert!(has_passed && !said.contains("\n# pass 0\n"), "{said}");
}
