//! The plugin that Hermes loads, run by Python with a stand-in for what Hermes gives it. The tests are in `test_plugin.py`.

use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};

use bark_testkit::process::output;
use rustix::process::{Pid, Signal, kill_process_group};

/// Hermes brings a Python of its own, which is newer. This is the oldest that a Mac has.
const READS_IT: &str = "import sys; sys.exit(sys.version_info < (3, 9))";

/// Python and the programs that it starts. Where one hangs, all of them end with the test.
struct Group(Pid);

impl Drop for Group {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = kill_process_group(self.0, Signal::KILL);
        }
    }
}

fn python(args: &[&str]) -> Command {
    let mut python = Command::new("python3");
    python.args(args);
    python.current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests"));
    // Nothing of it stays in the repository.
    python.env("PYTHONDONTWRITEBYTECODE", "1");
    python
}

fn passes(class: &str) {
    let has = python(&["-c", READS_IT]).status();
    if !has.is_ok_and(|its| its.success()) {
        eprintln!("not tried: there is no `python3`, or it is older than 3.9");
        return;
    }
    let mut python = python(&["-m", "unittest", &format!("test_plugin.{class}")]);
    python.stdin(Stdio::null()).stdout(Stdio::piped());
    let python = python.stderr(Stdio::piped()).process_group(0).spawn();
    let python = python.unwrap();
    let _group = Group(Pid::from_child(&python));
    let ran = output(python);
    let said = String::from_utf8_lossy(&ran.stderr);
    assert!(ran.status.success(), "{said}");
    assert!(!said.contains("Ran 0 tests"), "{said}");
}

/// One test for each class: they run side by side.
macro_rules! classes {
    ($($test:ident: $class:literal,)*) => {
        $(#[test]
        fn $test() {
            passes($class);
        })*

        #[test]
        fn no_class_is_left_out() {
            let tests = include_str!("test_plugin.py").lines();
            let classes: Vec<_> = tests
                .filter_map(|line| line.strip_prefix("class ")?.strip_suffix("(unittest.TestCase):"))
                .collect();
            assert_eq!(classes, [$($class),*]);
        }
    };
}

classes! {
    hermes_gets_the_tools: "Tools",
    each_conversation_has_a_process: "Conversations",
    calls_are_answered: "Calls",
    an_idle_conversation_is_woken: "Waking",
    a_prompt_hears_what_waits: "Prompts",
    a_fault_costs_no_conversation: "Faults",
    the_processes_end: "Ends",
}
