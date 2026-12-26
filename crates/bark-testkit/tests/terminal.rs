//! The terminal that tests give a program.

use std::process::{Command, Stdio};

use bark_testkit::terminal::Terminal;

/// What it shows comes in order, with what was typed, and the answer is typed after the question.
#[test]
fn a_program_asks_at_it_and_reads_the_answer() {
    let terminal = Terminal::new();
    let asks = "[ -t 0 ] && [ -t 1 ] && [ -t 2 ] || exit 9
        printf 'before\\nAre you there? '; read answer; echo \"so: $answer\"; echo aside >&2; exit 3";
    let mut sh = Command::new("sh");
    sh.args(["-c", asks]);
    sh.stdin(terminal.end())
        .stdout(terminal.end())
        .stderr(terminal.end());
    let seen = terminal.run(&mut sh, &[("there? ", "yes\n")]);
    assert_eq!(seen.status.code(), Some(3), "{seen:?}");
    assert_eq!(
        seen.terminal,
        "before\nAre you there? yes\nso: yes\naside\n"
    );
    assert_eq!((seen.stdout.as_str(), seen.stderr.as_str()), ("", ""));
}

/// An output that is a pipe is kept apart, and is no terminal for the program.
#[test]
fn an_output_can_be_a_pipe_beside_it() {
    let terminal = Terminal::new();
    let mut sh = Command::new("sh");
    sh.args([
        "-c",
        "[ -t 0 ] && [ ! -t 1 ] && [ -t 2 ] && echo piped && echo shown >&2",
    ]);
    sh.stdin(terminal.end())
        .stdout(Stdio::piped())
        .stderr(terminal.end());
    let seen = terminal.run(&mut sh, &[]);
    assert!(seen.status.success(), "{seen:?}");
    assert_eq!(
        (seen.terminal.as_str(), seen.stdout.as_str()),
        ("shown\n", "piped\n")
    );
}
