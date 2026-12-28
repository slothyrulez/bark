//! A question to another program, which may hang, say too much or leave children behind.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use bark_client::{
    ASK_SLACK, STATE_PATIENCE, STATE_WITHIN, Unanswered, ask, ask_while, state_fits, tell,
};

const SOON: Duration = Duration::from_secs(20);
const MOST: usize = 16 * 1024;

/// For a program that writes a note. Long enough that it has written it before, also on a busy computer:
/// ended earlier, it would leave no note, or one from before it did what the test is about.
const PATIENCE: Duration = Duration::from_secs(3);

/// It hangs for 61 seconds. This says that it was ended, and leaves room for a busy computer.
const ENDED: Duration = Duration::from_secs(20);

fn sh(does: &str) -> Command {
    let mut sh = Command::new("sh");
    sh.args(["-c", does]);
    sh
}

/// A program that ends well and prints `2.1.7`, while a child of it that has left its group holds its
/// output for a minute. The child writes its id into the note when it has left, and the program waits
/// for that.
fn with_a_child_elsewhere(note: &Path) -> Command {
    let does = "my $outer = getpgrp(getppid()); \
        if (fork() == 0) { setpgrp(0, $outer) or die; \
            open(my $note, '>', $ARGV[0]); print $note $$; close($note); sleep 61; exit } \
        select(undef, undef, undef, 0.01) until -s $ARGV[0]; \
        $| = 1; print \"2.1.7\\n\"";
    let mut perl = Command::new("perl");
    perl.args(["-e", does]).arg(note);
    perl
}

/// The process whose id is in this file.
fn noted(note: &Path) -> rustix::process::Pid {
    let pid = fs::read_to_string(note).unwrap().trim().parse().unwrap();
    rustix::process::Pid::from_raw(pid).unwrap()
}

/// The process whose id is in this file must end, soon.
fn gone(note: &Path) {
    let pid = noted(note);
    let until = Instant::now() + SOON;
    while rustix::process::test_kill_process(pid).is_ok() {
        assert!(Instant::now() < until, "the child is still there");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn it_gives_what_the_program_printed_and_whether_it_ended_well() {
    let answer = ask(&mut sh("echo one; echo two; echo aside >&2"), SOON, MOST).unwrap();
    assert_eq!((answer.said.as_str(), answer.well), ("one\ntwo\n", true));
    // What it wrote about errors is kept apart.
    assert_eq!(answer.aside, "aside\n");
    let answer = ask(&mut sh("echo one; exit 3"), SOON, MOST).unwrap();
    assert_eq!((answer.said.as_str(), answer.well), ("one\n", false));
    // With what it ended, for a program that says more with that than yes and no.
    assert_eq!(answer.code, Some(3));
    let answer = ask(&mut sh("kill -TERM $$"), SOON, MOST).unwrap();
    assert_eq!((answer.well, answer.code), (false, None));
    // Nobody types an answer.
    let answer = ask(&mut sh("cat; echo end"), SOON, MOST).unwrap();
    assert_eq!(answer.said, "end\n");
    let answer = ask(&mut sh("printf 'a\\377b'"), SOON, MOST).unwrap();
    assert_eq!(answer.said, "a\u{fffd}b");
}

#[test]
fn a_program_that_is_not_there_or_cannot_be_run_is_told_apart() {
    let folder = tempfile::tempdir().unwrap();
    let missing = ask(&mut Command::new(folder.path().join("none")), SOON, MOST);
    assert_eq!(missing.err(), Some(Unanswered::Missing));
    let file = folder.path().join("file");
    fs::write(&file, "#!/bin/sh\n").unwrap();
    let unstarted = ask(&mut Command::new(file), SOON, MOST);
    assert_eq!(unstarted.err(), Some(Unanswered::Unstarted));
}

#[test]
fn a_program_that_hangs_is_ended_with_its_children() {
    let folder = tempfile::tempdir().unwrap();
    let note = folder.path().join("child");
    let does = format!("sleep 61 & echo $! > {}; echo early; wait", note.display());
    let started = Instant::now();
    let silent = ask(&mut sh(&does), PATIENCE, MOST);
    assert_eq!(silent.err(), Some(Unanswered::Silent));
    assert!(started.elapsed() < ENDED, "{:?}", started.elapsed());
    gone(&note);
}

/// It left its group for the one of whoever asks, so what ends the group does not reach it.
#[test]
fn a_program_that_hangs_in_another_group_is_ended_too() {
    let folder = tempfile::tempdir().unwrap();
    let note = folder.path().join("child");
    // The note comes after the other group: where there is one, the program had left its own.
    let does = "setpgrp(0, getpgrp(getppid())) or die; \
        open(my $note, '>', $ARGV[0]); print $note $$; close($note); sleep 61";
    let mut perl = Command::new("perl");
    perl.args(["-e", does]).arg(&note);
    let started = Instant::now();
    let silent = ask(&mut perl, PATIENCE, MOST);
    assert_eq!(silent.err(), Some(Unanswered::Silent));
    assert!(started.elapsed() < ENDED, "{:?}", started.elapsed());
    gone(&note);
}

/// The program has ended well, and a child that left its group still holds its output. Nothing ends that
/// child, so the answer does not wait for the end of the output either.
#[test]
fn a_child_in_another_group_that_keeps_the_output_open_holds_up_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let note = folder.path().join("child");
    let started = Instant::now();
    let answer = ask(&mut with_a_child_elsewhere(&note), SOON, MOST).unwrap();
    let took = started.elapsed();
    // It is still there, and it is this test's to end.
    let ended = rustix::process::kill_process(noted(&note), rustix::process::Signal::KILL);
    assert_eq!(
        (answer.said.as_str(), answer.well, answer.cut),
        ("2.1.7\n", true, false)
    );
    assert!(
        ended.is_ok(),
        "the child was ended, though it had left the group"
    );
    assert!(took < ENDED, "{took:?}");
}

/// The program has ended, and something it started still holds its output.
#[test]
fn a_child_that_keeps_the_output_open_holds_up_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let note = folder.path().join("child");
    let does = format!("sleep 61 & echo $! > {}; echo 2.1.7", note.display());
    let started = Instant::now();
    let answer = ask(&mut sh(&does), SOON, MOST).unwrap();
    assert_eq!((answer.said.as_str(), answer.well), ("2.1.7\n", true));
    assert!(started.elapsed() < Duration::from_secs(10));
    gone(&note);
}

#[test]
fn of_a_program_that_says_too_much_only_the_start_is_kept() {
    let much = "head -c 300000 /dev/zero | tr '\\0' x";
    let does = format!("{much}; {much} >&2; echo; echo end >&2");
    let answer = ask(&mut sh(&does), SOON, 1000).unwrap();
    assert_eq!(answer.said, "x".repeat(1000));
    assert_eq!(answer.aside, "x".repeat(1000));
    assert!(answer.well && answer.cut);
    // One that never stops is ended like one that hangs.
    let endless = ask(&mut sh("yes"), Duration::from_millis(300), 1000);
    assert_eq!(endless.err(), Some(Unanswered::Silent));
}

/// Where it was cut, a line may end that the program went on with: `2.1.7` of `2.1.77`. Whoever reads an answer
/// line by line gets no such line.
#[test]
fn an_answer_says_whether_it_was_cut_and_gives_only_whole_lines() {
    let lines = |does: &str, most| {
        let answer = ask(&mut sh(does), SOON, most).unwrap();
        let lines: Vec<_> = answer.lines().map(str::to_owned).collect();
        (lines.join("|"), answer.cut)
    };
    assert_eq!(lines("echo one; echo two", 8), ("one|two".into(), false));
    assert_eq!(lines("echo one; echo two", 7), ("one".into(), true));
    assert_eq!(lines("echo one; echo two", 5), ("one".into(), true));
    // It ends with a line that is whole.
    assert_eq!(lines("echo one; echo two", 4), ("one".into(), true));
    assert_eq!(lines("echo one; echo two", 3), (String::new(), true));
    assert_eq!(lines("echo one; echo two", 0), (String::new(), true));
    // A program may leave out the end of its last line. Nothing was cut then.
    assert_eq!(lines("printf 'one\\ntwo'", 7), ("one|two".into(), false));
    assert_eq!(lines("printf 'one\\ntwo'", 6), ("one".into(), true));
    assert_eq!(lines("true", 0), (String::new(), false));
    // Only what it printed counts, not what it wrote about errors.
    assert_eq!(lines("echo one; echo zebra >&2", 4), ("one".into(), false));
}

/// Whoever asks may end before the program does. Then the program is ended as when its time is over, with
/// its children, and long before that.
#[test]
fn a_program_is_ended_when_whoever_asks_goes_on_no_more() {
    let folder = tempfile::tempdir().unwrap();
    let note = folder.path().join("child");
    let hangs = format!("sleep 61 & echo $! > '{}'; wait", note.display());
    let started = Instant::now();
    // The shell makes the file before it writes into it.
    let is_noted = || fs::metadata(&note).is_ok_and(|its| its.len() > 0);
    let goes_on = || !is_noted() || started.elapsed() < Duration::from_millis(500);
    let answer = ask_while(&mut sh(&hangs), Duration::from_secs(60), MOST, &goes_on);
    assert_eq!(answer.err(), Some(Unanswered::Silent));
    assert!(started.elapsed() < ENDED, "{:?}", started.elapsed());
    gone(&note);
    // One that is not asked to go on at all is started and ended at once.
    let started = Instant::now();
    let answer = ask_while(&mut sh("sleep 61"), Duration::from_secs(60), MOST, &|| {
        false
    });
    assert_eq!(answer.err(), Some(Unanswered::Silent));
    assert!(started.elapsed() < ENDED, "{:?}", started.elapsed());
}

/// What it wrote about errors is kept to the same length, and it is the start that is kept. Whoever tells
/// failures apart by the last line of it must know that this line may be gone.
#[test]
fn an_answer_says_whether_what_it_wrote_about_errors_was_cut() {
    let much = "head -c 20000 /dev/zero | tr '\\0' x >&2; echo missing >&2; exit 3";
    let answer = ask(&mut sh(much), SOON, MOST).unwrap();
    assert_eq!((answer.aside.len(), answer.well), (MOST, false));
    assert!(answer.aside_cut && !answer.cut);
    assert!(!answer.aside.contains("missing"));

    let little = "echo one; echo missing >&2; exit 3";
    let answer = ask(&mut sh(little), SOON, MOST).unwrap();
    assert_eq!((answer.aside.as_str(), answer.well), ("missing\n", false));
    assert!(!answer.aside_cut && !answer.cut);
    // Each output by itself.
    let answer = ask(&mut sh(little), SOON, 3).unwrap();
    assert_eq!(answer.said, "one");
    assert!(answer.aside_cut && answer.cut);
    let answer = ask(&mut sh("echo one; exit 3"), SOON, 3).unwrap();
    assert!(!answer.aside_cut && answer.cut);
}

/// What an extension checks when it is built: its questions to the agent program, each with `ASK_SLACK`,
/// are over within `STATE_WITHIN`.
#[test]
fn the_questions_of_state_fit_when_their_limits_and_the_slack_of_each_do() {
    let (second, milli) = (Duration::from_secs(1), Duration::from_millis(1));
    // As the page for extensions says. The rest is for the start of the extension.
    assert_eq!((STATE_WITHIN, STATE_PATIENCE), (9 * second, 10 * second));
    let longest = STATE_WITHIN - ASK_SLACK;
    assert!(state_fits(&[]));
    assert!(state_fits(&[longest]));
    assert!(!state_fits(&[longest + milli]));
    // The slack counts for each question.
    assert!(!state_fits(&[longest - milli, milli]));
    assert!(state_fits(&[3 * second, 3 * second]));
    assert!(!state_fits(&[3 * second, 3 * second, milli]));
    assert!(state_fits(&[5 * second]));
    assert!(!state_fits(&[Duration::MAX, Duration::MAX]));
}

/// An extension adds up its limits of time with `ASK_SLACK` for each question, and bark waits only so long
/// for all of them. So the answer may come no later than that after the patience, by any way out. Here the
/// longest one that a test can make: the program has ended, and a child that nobody ends holds its output.
#[test]
fn the_answer_comes_at_the_latest_so_long_after_the_patience() {
    let folder = tempfile::tempdir().unwrap();
    let note = folder.path().join("child");
    let answer = ask(&mut with_a_child_elsewhere(&note), SOON, MOST);
    // The program ends right after its note, however late it started. So nothing but the slack may follow.
    let written = fs::metadata(&note).unwrap().modified().unwrap();
    let took = written.elapsed().unwrap();
    let _ = rustix::process::kill_process(noted(&note), rustix::process::Signal::KILL);
    assert_eq!(answer.unwrap().said, "2.1.7\n");
    assert!(took <= ASK_SLACK, "{took:?}");

    // And one that hangs, and is ended.
    let started = Instant::now();
    let answer = ask(&mut sh("sleep 61"), PATIENCE, MOST);
    let took = started.elapsed();
    assert_eq!(answer.unwrap_err(), Unanswered::Silent);
    assert!(took >= PATIENCE, "{took:?}");
    assert!(took <= PATIENCE + ASK_SLACK, "{took:?}");
}

/// For a program that only does something. It stays in the group of whoever starts it, and so it ends with it.
#[test]
fn a_program_that_is_told_to_do_something_stays_in_the_group() {
    let does = |does: &str| tell(&mut sh(does), SOON).unwrap().code();
    assert_eq!((does("exit 0"), does("exit 3")), (Some(0), Some(3)));
    assert_eq!(does("kill -9 $$"), None);
    let same = "[ \"$(ps -o pgid= -p $$ | tr -d ' ')\" = \"$(ps -o pgid= -p $PPID | tr -d ' ')\" ]";
    assert_eq!(does(same), Some(0));
    // It reads nothing, and nobody waits for what it prints.
    assert_eq!(does("cat; echo zebra; echo zebra >&2"), Some(0));
    let started = Instant::now();
    let hangs = tell(&mut sh("exec sleep 61"), Duration::from_millis(300));
    assert_eq!(hangs.err(), Some(Unanswered::Silent));
    assert!(started.elapsed() < ENDED, "{:?}", started.elapsed());
    let missing = tell(&mut Command::new("/nowhere/none"), SOON);
    assert_eq!(missing.err(), Some(Unanswered::Missing));
}
