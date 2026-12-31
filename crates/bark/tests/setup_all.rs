//! `bark setup` without a name: every agent program that bark knows, in one go, with one question for all of
//! them. Against stand-ins for the parts of bark, whose words and endings each test sets, next to a bark of
//! their own. Never against the real agent programs.

mod place;

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use bark_testkit::process::{output, run, write_program};
use bark_testkit::terminal::{Seen, Terminal};
use serde_json::{Value, json};
use tempfile::TempDir;

const LAST: &str =
    "`bark setup --write` adds what is missing, and `bark setup --remove` takes it out again.\n";
const ASKS: &str = "? [y/N] ";

fn name(word: &str) -> &'static str {
    match word {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "agy" => "Antigravity",
        _ => panic!("{word}"),
    }
}

/// What a part shows of what it would do. It ends as the real ones end theirs, with one line end.
fn plan(word: &str) -> String {
    let name = name(word);
    format!(
        "bark needs a server in {name}. Nothing has changed yet.\n\nThe server:\n\n{word} mcp add bark\n"
    )
}

fn is_in(word: &str) -> String {
    format!("bark is already in {}.\n", name(word))
}

fn added(word: &str) -> String {
    format!("bark is in {} now.\n", name(word))
}

/// What `--remove` says where bark was not in.
fn gone(word: &str) -> String {
    format!("bark is not in {}.\n", name(word))
}

/// The same where the agent program is not there either.
fn nothing(word: &str) -> String {
    format!(
        "bark is not in {}, and `{word}` is not on the PATH.\n",
        name(word)
    )
}

fn removed(word: &str) -> String {
    format!("bark is no longer in {}.\n", name(word))
}

/// A bark with stand-ins for its parts next to it, and folders of its own.
struct Parts {
    /// On the disk of the bark that Cargo built, so that it is another name of that file and no copy. All else is in
    /// the usual folder for temporary files, which may be in memory.
    programs: TempDir,
    root: TempDir,
}

impl Parts {
    /// With a part for each of these agent programs. What it says and how it ends is set afterwards.
    fn new(words: &[&str]) -> Self {
        let parts = Self {
            programs: tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap(),
            root: tempfile::tempdir().unwrap(),
        };
        for folder in ["home", "config", "data", "runtime"] {
            fs::create_dir(parts.path(folder)).unwrap();
        }
        place::copy(&parts.bark(), &[]);
        for word in words {
            let folder = parts.path(word);
            fs::create_dir(&folder).unwrap();
            // `setup` alone is "plan" here, `setup --write` is "write", `setup --remove` is "remove". For each
            // there may be a file with what it prints, one with what it says of a fault, one with the number that
            // it ends with, and one with what it does before all that.
            let part = format!(
                r#"#!/bin/sh
dir='{folder}'
if [ "$1" = --version ]; then
    [ -f "$dir/version" ] && {{ cat "$dir/version"; exit 0; }}
    echo 'bark-{word} 0.2.0'; echo 'bark extension 1'; exit 0
fi
what=${{4:-plan}}; what=${{what#--}}
[ "$3" = reads ] && what=reads
echo "$what" >> "$dir/calls"
[ -f "$dir/$what.sh" ] && . "$dir/$what.sh"
[ -f "$dir/$what.out" ] && cat "$dir/$what.out"
[ -f "$dir/$what.err" ] && cat "$dir/$what.err" >&2
exit "$(cat "$dir/$what.code" 2>/dev/null || echo 0)"
"#,
                folder = folder.display()
            );
            write_program(&parts.programs.path().join(format!("bark-{word}")), &part);
        }
        parts
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn bark(&self) -> PathBuf {
        self.programs.path().join("bark")
    }

    /// What this part prints, what it says of a fault, and how it ends, for one of "plan", "write", "remove".
    fn says(&self, word: &str, what: &str, code: u8, out: &str, err: &str) {
        let file = |end: &str| self.path(word).join(format!("{what}.{end}"));
        fs::write(file("out"), out).unwrap();
        fs::write(file("err"), err).unwrap();
        fs::write(file("code"), code.to_string()).unwrap();
    }

    /// What it says when `bark status` asks whether sessions can read what they get.
    fn reads(&self, word: &str, said: &str, code: u8) {
        self.says(word, "reads", code, said, "");
    }

    /// What it does first, as lines for a shell. `$dir` is its folder.
    fn does(&self, word: &str, what: &str, lines: &str) {
        fs::write(self.path(word).join(format!("{what}.sh")), lines).unwrap();
    }

    /// bark is not in this agent program: the part shows a plan, `--write` puts it in, and then it is in.
    fn is_new(&self, word: &str) {
        self.says(word, "plan", 0, &plan(word), "");
        self.says(word, "write", 0, &added(word), "");
        self.says(word, "remove", 0, &gone(word), "");
        self.changes(word);
    }

    /// bark is in it: nothing to do, and `--remove` takes it out.
    fn is_in(&self, word: &str) {
        self.says(word, "plan", 3, &is_in(word), "");
        self.says(word, "write", 0, &is_in(word), "");
        self.says(word, "remove", 0, &removed(word), "");
        self.changes(word);
    }

    /// After `--write` the part says what one says that bark is in, and after `--remove` what a new one says.
    fn changes(&self, word: &str) {
        let puts = |file: &str, text: &str| format!("printf '%s' '{text}' > \"$dir/{file}\"\n");
        let written = [
            puts("plan.code", "3"),
            puts("plan.out", &is_in(word)),
            puts("write.out", &is_in(word)),
            puts("remove.out", &removed(word)),
        ];
        let taken_out = [
            puts("plan.code", "0"),
            puts("plan.out", &plan(word)),
            puts("write.out", &added(word)),
            puts("remove.out", &gone(word)),
        ];
        // When it ends, after what it says this time: the stand-in reads these lines first.
        let later = |lines: [String; 4]| {
            let lines = lines.concat().replace('\'', "'\\''");
            format!("trap '{lines}' EXIT\n")
        };
        self.does(word, "write", &later(written));
        self.does(word, "remove", &later(taken_out));
    }

    /// The agent program is not on this computer. Whoever asks for a change without it hears that it is a fault.
    fn is_not_found(&self, word: &str) {
        let none = format!(
            "bark finds no {}: `{word}` is not on the PATH.\n",
            name(word)
        );
        self.says(word, "plan", 4, &none, "");
        self.says(word, "write", 1, "", &format!("bark: {none}"));
        self.says(word, "remove", 4, &nothing(word), "");
    }

    /// What this part was started for, in order.
    fn calls(&self, word: &str) -> Vec<String> {
        let calls = fs::read_to_string(self.path(word).join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.bark());
        command
            .arg("setup")
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", self.path("home"))
            .env("BARK_CONFIG_DIR", self.path("config"))
            .env("BARK_DATA_DIR", self.path("data"))
            .env("BARK_RUNTIME_DIR", self.path("runtime"));
        command
    }

    /// Without a terminal: what it printed, what it said of faults, and how it ended.
    fn run(&self, args: &[&str]) -> (String, String, Option<i32>) {
        outputs(run(&mut self.command(args)))
    }

    /// At a terminal, with somebody who types `typed` when the question is there.
    fn at_terminal(&self, args: &[&str], typed: Option<&str>) -> Seen {
        let terminal = Terminal::new();
        let mut command = self.command(args);
        terminal.gives(&mut command);
        let typed: Vec<_> = typed.iter().map(|typed| (ASKS, *typed)).collect();
        let mut seen = terminal.run(&mut command, &typed);
        seen.terminal = unhurried(&seen.terminal);
        seen
    }

    fn record(&self) -> PathBuf {
        self.path("data/agents.json")
    }

    /// What bark keeps of how each agent program stood when setup last looked.
    fn kept(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(self.record()).unwrap()).unwrap()
    }
}

fn outputs(ran: Output) -> (String, String, Option<i32>) {
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        text(ran.stdout),
        unhurried(&text(ran.stderr)),
        ran.status.code(),
    )
}

/// Without what bark says when a part takes more than a second, which it may on a busy computer.
fn unhurried(said: &str) -> String {
    let waits = |line: &&str| line.starts_with("bark: waiting for bark-");
    said.split_inclusive('\n')
        .filter(|line| !waits(line))
        .collect()
}

fn record(words: &[(&str, &str)]) -> Value {
    let agents: serde_json::Map<_, _> = words
        .iter()
        .map(|(word, stands)| ((*word).to_owned(), json!(stands)))
        .collect();
    json!({"version": 1, "agents": agents})
}

fn all_new() -> Parts {
    let parts = Parts::new(&["claude", "codex", "agy"]);
    for word in ["claude", "codex", "agy"] {
        parts.is_new(word);
    }
    parts
}

/// Only Claude Code is on this computer, as for most people. Bark's other parts are there, and say nothing.
fn only_claude() -> Parts {
    let parts = Parts::new(&["claude", "codex", "agy"]);
    parts.is_new("claude");
    parts.is_not_found("codex");
    parts.is_not_found("agy");
    parts
}

/// Each plan under the name of its agent program, one question that names them all, and after the yes what each
/// part says that it did, and what came of all of it.
#[test]
fn everything_that_is_new_is_shown_and_asked_for_once() {
    let parts = all_new();
    let plans = format!(
        "== Claude Code\n\n{}\n== Codex\n\n{}\n== Antigravity\n\n{}\n",
        plan("claude"),
        plan("codex"),
        plan("agy")
    );

    // Asked what it would do, it says so and how to have it done, once.
    let (shown, faults, code) = parts.run(&[]);
    let last = "`bark setup --write` adds all of it, and `bark setup --remove` takes it out again. With a name \
        it is only that one: `bark setup claude --write`.\n";
    assert_eq!(shown, format!("{plans}{last}"));
    assert_eq!((faults.as_str(), code), ("", Some(0)));
    for word in ["claude", "codex", "agy"] {
        assert_eq!(parts.calls(word), ["plan"], "{word}");
    }

    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    let expected = format!(
        "{plans}Add bark to Claude Code, Codex and Antigravity{ASKS}y\n\n\
        == Claude Code\n\n{}\n== Codex\n\n{}\n== Antigravity\n\n{}\n\
        bark is in Claude Code, Codex and Antigravity now.\n",
        added("claude"),
        added("codex"),
        added("agy")
    );
    assert_eq!(seen.terminal, expected);
    assert_eq!(seen.status.code(), Some(0));
    for word in ["claude", "codex", "agy"] {
        // Once more just before it is written: the yes was for the plan that was shown.
        assert_eq!(
            parts.calls(word),
            ["plan", "plan", "plan", "write"],
            "{word}"
        );
    }
}

/// One plan needs no title, and what is in already is one line before it. The question names only what is new,
/// and a program that was not found is not spoken of.
#[test]
fn one_that_is_new_beside_one_that_is_in_stands_without_a_title() {
    let parts = Parts::new(&["claude", "codex", "agy"]);
    parts.is_in("claude");
    parts.is_new("codex");
    parts.is_not_found("agy");

    let (shown, faults, code) = parts.run(&[]);
    assert_eq!(
        shown,
        format!("{}\n{}\n{LAST}", is_in("claude"), plan("codex"))
    );
    assert_eq!((faults.as_str(), code), ("", Some(0)));

    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    let expected = format!(
        "{}\n{}\nAdd bark to Codex{ASKS}y\n\n{}",
        is_in("claude"),
        plan("codex"),
        added("codex")
    );
    assert_eq!(seen.terminal, expected);
    assert_eq!(seen.status.code(), Some(0));
    assert_eq!(parts.calls("claude"), ["plan", "plan"]);
    assert_eq!(parts.calls("agy"), ["plan", "plan"]);
}

/// With one agent program on the computer, `bark setup` reads as it did when Claude Code was the only one that
/// bark knew. But `--write` at a terminal shows what it will do and asks, here too: one rule, whatever is there.
#[test]
fn claude_code_alone_reads_as_before_but_for_the_question() {
    let parts = only_claude();
    let (shown, faults, code) = parts.run(&[]);
    assert_eq!(shown, format!("{}\n{LAST}", plan("claude")));
    assert_eq!((faults.as_str(), code), ("", Some(0)));

    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    let expected = format!(
        "{}\nAdd bark to Claude Code{ASKS}y\n\n{}",
        plan("claude"),
        added("claude")
    );
    assert_eq!(seen.terminal, expected);
    assert_eq!(seen.status.code(), Some(0));

    // All is there now: one line, and nothing to ask.
    for args in [&[][..], &["--write"]] {
        let seen = parts.at_terminal(args, None);
        assert_eq!(seen.terminal, is_in("claude"), "{args:?}");
        assert_eq!(seen.status.code(), Some(0), "{args:?}");
    }

    let (shown, faults, code) = parts.run(&["--remove"]);
    assert_eq!(shown, removed("claude"));
    assert_eq!((faults.as_str(), code), ("", Some(0)));
    // The others were asked whether they are there. And whether they have something of bark to take out: for that
    // nobody needs the agent program, and what they say when there is nothing is not worth a word.
    assert_eq!(
        parts.calls("codex"),
        ["plan", "plan", "plan", "plan", "remove"]
    );
}

/// What somebody types is for bark's question. A part is asked and answers, or does what it was told, and hears
/// nothing of it.
#[test]
fn no_part_gets_anything_to_read() {
    let parts = only_claude();
    let reads = |what: &str| format!("cat > \"$dir/{what}.read\"\n");
    for what in ["plan", "write", "remove"] {
        parts.does("claude", what, &reads(what));
    }
    let all: [&[&str]; 6] = [
        &[],
        &["--write"],
        &["--remove"],
        &["claude"],
        &["claude", "--write"],
        &["claude", "--remove"],
    ];
    for args in all {
        let mut command = parts.command(args);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        // bark may have ended before it is written.
        let _ = child.stdin.as_mut().unwrap().write_all(b"y\nsecret\n");
        let ran = output(child);
        assert_eq!(ran.status.code(), Some(0), "{args:?}: {ran:?}");
        for what in ["plan", "write", "remove"] {
            let read = fs::read_to_string(parts.path(&format!("claude/{what}.read")));
            assert_eq!(read.unwrap_or_default(), "", "{args:?}, {what}");
        }
    }
}

/// Only a yes is a yes. After anything else nothing was started that changes something, and it ends as a fault,
/// so that a script does not go on as if bark were there.
#[test]
fn anything_but_a_yes_changes_nothing() {
    for typed in ["n\n", "\n", "yes please\n", "no\n", "\u{4}"] {
        let parts = all_new();
        let seen = parts.at_terminal(&["--write"], Some(typed));
        assert!(
            seen.terminal.ends_with("\nNothing changed.\n"),
            "{typed:?}: {seen:?}"
        );
        assert_eq!(seen.status.code(), Some(1), "{typed:?}");
        for word in ["claude", "codex", "agy"] {
            assert_eq!(parts.calls(word), ["plan"], "{typed:?}, {word}");
        }
        assert_eq!(
            parts.kept(),
            record(&[("claude", "not_in"), ("codex", "not_in"), ("agy", "not_in")])
        );
    }
    for typed in ["y\n", "Y\n", "yes\n", "YES\n", " y \n"] {
        let parts = only_claude();
        let seen = parts.at_terminal(&["--write"], Some(typed));
        assert_eq!(seen.status.code(), Some(0), "{typed:?}: {seen:?}");
        assert_eq!(
            parts.calls("claude"),
            ["plan", "plan", "write"],
            "{typed:?}"
        );
    }
}

/// Where nobody can read the plans or answer, nothing is shown and nothing is asked: the command is the yes, as
/// for a script. A terminal is one only if all three are it. A question that goes where the plans did not go
/// would ask about what nobody saw.
#[test]
fn without_a_terminal_it_writes_without_a_question() {
    let parts = all_new();
    let (shown, faults, code) = parts.run(&["--write"]);
    let expected = format!(
        "== Claude Code\n\n{}\n== Codex\n\n{}\n== Antigravity\n\n{}\n\
        bark is in Claude Code, Codex and Antigravity now.\n",
        added("claude"),
        added("codex"),
        added("agy")
    );
    assert_eq!(shown, expected);
    assert_eq!((faults.as_str(), code), ("", Some(0)));

    // Each one of the three as something else, in turn.
    for pipe in 0..3 {
        let parts = only_claude();
        let terminal = Terminal::new();
        let mut command = parts.command(&["--write"]);
        let end = |at: usize, other: Stdio| if at == pipe { other } else { terminal.end() };
        command
            .stdin(end(0, Stdio::null()))
            .stdout(end(1, Stdio::piped()))
            .stderr(end(2, Stdio::piped()));
        let seen = terminal.run(&mut command, &[]);
        assert_eq!(seen.status.code(), Some(0), "{pipe}: {seen:?}");
        let all = unhurried(&format!("{}{}{}", seen.terminal, seen.stdout, seen.stderr));
        assert_eq!(all, added("claude"), "{pipe}");
        assert_eq!(parts.calls("claude"), ["plan", "write"], "{pipe}");
    }
}

/// One part that fails does not stop the next, and the last line says what is in and what is not.
#[test]
fn a_part_that_fails_after_the_yes_does_not_stop_the_others() {
    let parts = all_new();
    let why = "bark: `codex mcp add bark` failed. Codex said:\n    no\n";
    parts.says("codex", "write", 1, "", why);
    parts.does("codex", "write", "");
    let (shown, faults, code) = parts.run(&["--write"]);
    let expected = format!(
        "== Claude Code\n\n{}\n== Codex\n\n\n== Antigravity\n\n{}\n\
        bark is in Claude Code and Antigravity now. Setup could not finish in Codex: its reason is above. When \
        that is mended, `bark setup codex --write` finishes it.\n",
        added("claude"),
        added("agy")
    );
    assert_eq!(shown, expected);
    assert_eq!((faults.as_str(), code), (why, Some(1)));
    // It was asked once more how it stands, for what bark keeps of it.
    assert_eq!(parts.calls("codex"), ["plan", "write", "plan"]);
    assert_eq!(
        parts.kept(),
        record(&[("claude", "in"), ("codex", "not_in"), ("agy", "in")])
    );

    // Two that fail, and none that is in.
    let parts = all_new();
    for word in ["claude", "codex", "agy"] {
        parts.says(word, "write", 1, "", "bark: no\n");
        parts.does(word, "write", "");
    }
    let (shown, _, code) = parts.run(&["--write"]);
    let sum = "Setup could not finish in Claude Code, Codex and Antigravity: their reasons are above. When that \
        is mended, `bark setup --write` finishes it.\n";
    assert!(shown.ends_with(&format!("\n\n{sum}")), "{shown}");
    assert_eq!(code, Some(1));

    // A part that says of itself that all is there, and still ends with a fault, is in: so it says when Claude
    // Code has all hooks turned off.
    let parts = only_claude();
    parts.says(
        "claude",
        "write",
        1,
        "",
        "bark: bark is in Claude Code, but no session can be woken\n",
    );
    let (shown, faults, code) = parts.run(&["--write"]);
    assert_eq!(shown, "");
    assert_eq!(
        faults,
        "bark: bark is in Claude Code, but no session can be woken\n"
    );
    assert_eq!(code, Some(1));
    assert_eq!(parts.calls("claude"), ["plan", "write", "plan"]);
    assert_eq!(parts.kept()["agents"]["claude"], "in");
}

/// A part that cannot say what it would do is left out, with its reason, before anything is asked. The others
/// go on, and it ends as a fault: not all was done that was asked for.
#[test]
fn a_part_that_cannot_say_what_it_would_do_is_left_out() {
    let parts = all_new();
    let why = "the server `bark` in Codex starts /old/bark, and it is left alone: somebody set `env` for it";
    parts.says("codex", "plan", 1, "", &format!("bark: {why}\n"));

    let (shown, faults, code) = parts.run(&[]);
    assert_eq!(faults, format!("bark leaves Codex out: {why}\n"));
    // Only what was shown is what somebody can say yes to, so the last line names those parts.
    let last = "`bark setup claude --write` and `bark setup agy --write` add what is shown here, each its own. With \
        `--remove` they take it out again.\n";
    let plans = format!(
        "== Claude Code\n\n{}\n== Antigravity\n\n{}\n",
        plan("claude"),
        plan("agy")
    );
    assert_eq!(shown, format!("{plans}{last}"));
    assert_eq!(code, Some(1));

    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    let expected = format!(
        "bark leaves Codex out: {why}\n{plans}Add bark to Claude Code and Antigravity{ASKS}y\n\n\
        == Claude Code\n\n{}\n== Antigravity\n\n{}\n\
        bark is in Claude Code and Antigravity now. Codex was left out: its reason is above.\n",
        added("claude"),
        added("agy")
    );
    assert_eq!(seen.terminal, expected);
    assert_eq!(seen.status.code(), Some(1));
    assert_eq!(parts.calls("codex"), ["plan", "plan"]);
    // What was not learned is not kept: the word from before stays, and there was none.
    assert_eq!(parts.kept(), record(&[("claude", "in"), ("agy", "in")]));

    // One that was shown and one that was left out: as if somebody had named it.
    let parts = all_new();
    parts.says("codex", "plan", 1, "", "bark: no\n");
    parts.says("claude", "plan", 1, "", "bark: no\n");
    let (shown, _, code) = parts.run(&[]);
    let last = "`bark setup agy --write` adds what is missing, and `bark setup agy --remove` takes it out again.\n";
    assert_eq!((shown, code), (format!("{}\n{last}", plan("agy")), Some(1)));
    let (shown, _, code) = parts.run(&["--write"]);
    let sum = "Claude Code and Codex were left out: their reasons are above.\n";
    assert_eq!((shown, code), (format!("{}\n{sum}", added("agy")), Some(1)));

    parts.is_new("claude");
    // A reason of more than one line comes as the part wrote it, under the line that leads it in.
    parts.says(
        "codex",
        "plan",
        1,
        "",
        "bark: `codex mcp list` failed. Codex said:\n    no\n",
    );
    let (_, faults, _) = parts.run(&[]);
    let led_in = "bark leaves Codex out: `codex mcp list` failed. Codex said:\n    no\n";
    assert_eq!(faults, led_in);

    // The only one that is there, and it cannot say: no question, and no word about a yes.
    let parts = only_claude();
    parts.says("claude", "plan", 1, "", "bark: no\n");
    let seen = parts.at_terminal(&["--write"], None);
    assert_eq!(seen.terminal, "bark leaves Claude Code out: no\n");
    assert_eq!(seen.status.code(), Some(1));
}

/// What a part may take and say for its plan has a limit, and how it ends is read: one that is over it is left
/// out as well, and nothing that it started is left behind.
#[test]
fn a_part_that_takes_too_long_or_says_too_much_is_left_out() {
    let parts = all_new();
    let lasts = "sleep 300 &\necho $! > \"$dir/child\"\nwait\n";
    parts.does("claude", "plan", lasts);
    parts.says("codex", "plan", 0, &"too much\n".repeat(2000), "");
    parts.does("agy", "plan", "echo half\nkill -KILL $$\n");
    let started = std::time::Instant::now();
    let ran = run(&mut parts.command(&["--write"]));
    // Whoever waits is told for what, after a second. On a busy computer another part may take that long as well,
    // and before this one.
    let told = String::from_utf8_lossy(&ran.stderr).into_owned();
    assert!(
        told.lines()
            .any(|line| line == "bark: waiting for bark-claude"),
        "{told}"
    );
    let (shown, faults, code) = outputs(ran);
    let took = started.elapsed();
    assert!((10..20).contains(&took.as_secs()), "{took:?}");
    assert_eq!(shown, "");
    let expected = "bark leaves Claude Code out: `bark-claude setup` did not answer within 10 seconds\n\
        bark leaves Codex out: its plan is longer than bark shows here. `bark setup codex` shows it, and \
        `bark setup codex --write` adds it\n\
        bark leaves Antigravity out: `bark-agy setup` was ended before it was done\n";
    assert_eq!(faults, expected);
    assert_eq!(code, Some(1));
    for word in ["claude", "codex", "agy"] {
        assert_eq!(parts.calls(word), ["plan"], "{word}");
    }
    let child = fs::read_to_string(parts.path("claude/child")).unwrap();
    let alive = Command::new("kill").args(["-0", child.trim()]).output();
    assert!(!alive.unwrap().status.success(), "{child} still runs");

    // One that ends with a number that says nothing, or says nothing at all.
    let parts = only_claude();
    parts.says("claude", "plan", 7, "half a plan\n", "");
    let (shown, faults, code) = parts.run(&[]);
    assert_eq!(shown, "");
    assert_eq!(
        faults,
        "bark leaves Claude Code out: `bark-claude setup` ended with 7 and gave no reason\n"
    );
    assert_eq!(code, Some(1));
    parts.says("claude", "plan", 0, "\n", "");
    let (_, faults, code) = parts.run(&[]);
    assert_eq!(
        faults,
        "bark leaves Claude Code out: `bark-claude setup` showed nothing\n"
    );
    assert_eq!(code, Some(1));
}

/// A program that was not found is named only when none was: then there is nothing that setup could do.
#[test]
fn with_no_agent_program_at_all_it_says_which_ones_it_knows() {
    let parts = Parts::new(&["claude", "codex", "agy"]);
    for word in ["claude", "codex", "agy"] {
        parts.is_not_found(word);
    }
    let none = "bark: bark finds no agent program that it knows: Claude Code, Codex, Antigravity, pi, OpenCode, Hermes\n";
    for args in [&[][..], &["--write"], &["--remove"]] {
        let seen = parts.at_terminal(args, None);
        assert_eq!(seen.terminal, none, "{args:?}");
        assert_eq!(seen.status.code(), Some(1), "{args:?}");
    }
    assert_eq!(parts.calls("codex"), ["plan", "plan", "remove"]);
    assert_eq!(
        parts.kept(),
        record(&[
            ("claude", "not_found"),
            ("codex", "not_found"),
            ("agy", "not_found")
        ])
    );
}

/// The part for Claude Code comes with every bark, so it is said when it is missing. Another one that is not
/// there is passed over without a word. One that is there and is no part of this bark is said, and not asked.
#[test]
fn a_part_that_is_missing_or_not_of_this_bark() {
    let parts = Parts::new(&["codex"]);
    parts.is_in("codex");
    let (shown, faults, code) = parts.run(&[]);
    assert_eq!(shown, is_in("codex"));
    let missing = format!(
        "bark leaves Claude Code out: the program `bark-claude` is missing: {}. It comes with bark and \
        belongs next to it. Install bark again, with the `install.sh` of the same release or with `make \
        install`\n",
        parts
            .programs
            .path()
            .canonicalize()
            .unwrap()
            .join("bark-claude")
            .display()
    );
    assert_eq!(faults, missing);
    assert_eq!(code, Some(1));

    let parts = Parts::new(&["claude", "codex"]);
    parts.is_in("claude");
    parts.is_new("codex");
    fs::write(
        parts.path("codex/version"),
        "bark-codex 0.2.0\nbark extension 99\n",
    )
    .unwrap();
    for args in [&[][..], &["--write"], &["--remove"]] {
        let (_, faults, code) = parts.run(args);
        let other =
            "bark leaves Codex out: `bark-codex` is left alone: 0.2.0, made for another bark\n";
        assert_eq!(faults, other, "{args:?}");
        assert_eq!(code, Some(1), "{args:?}");
    }
    assert!(parts.calls("codex").is_empty());
}

/// Taking it out needs no question. Every part is asked in turn, and one that fails does not stop the next.
#[test]
fn it_is_taken_out_of_all_of_them_without_a_question() {
    let parts = Parts::new(&["claude", "codex", "agy"]);
    parts.is_in("claude");
    parts.is_in("codex");
    parts.is_new("agy");
    let seen = parts.at_terminal(&["--remove"], None);
    let expected = format!("{}{}{}", removed("claude"), removed("codex"), gone("agy"));
    assert_eq!(seen.terminal, expected);
    assert_eq!(seen.status.code(), Some(0));
    assert_eq!(parts.calls("agy"), ["remove"]);
    let out = record(&[
        ("claude", "not_wanted"),
        ("codex", "not_wanted"),
        ("agy", "not_wanted"),
    ]);
    assert_eq!(parts.kept(), out);

    let parts = Parts::new(&["claude", "codex", "agy"]);
    parts.is_in("claude");
    parts.is_not_found("codex");
    parts.is_in("agy");
    parts.says(
        "claude",
        "remove",
        1,
        "",
        "bark: its server is still there\n",
    );
    parts.does("claude", "remove", "");
    parts.run(&[]);
    let (shown, faults, code) = parts.run(&["--remove"]);
    assert_eq!(shown, removed("agy"));
    assert_eq!(faults, "bark: its server is still there\n");
    assert_eq!(code, Some(1));
    // One whose agent program is not there is asked too, and has nothing: that is no fault, and is not said.
    assert_eq!(parts.calls("codex"), ["plan", "remove"]);
    let kept = record(&[
        ("claude", "in"),
        ("codex", "not_found"),
        ("agy", "not_wanted"),
    ]);
    assert_eq!(parts.kept(), kept);
    // Nor is bark in it, whatever was kept. But nobody said that they do not want it there.
    let was_in = record(&[("codex", "in")]).to_string();
    fs::write(parts.record(), was_in).unwrap();
    parts.run(&["--remove"]);
    assert_eq!(parts.kept()["agents"]["codex"], "not_found");
    let unwanted = record(&[("codex", "not_wanted")]).to_string();
    fs::write(parts.record(), unwanted).unwrap();
    parts.run(&["--remove"]);
    assert_eq!(parts.kept()["agents"]["codex"], "not_wanted");

    // One whose agent program is gone, and that still has something of bark which it cannot take out.
    let parts = only_claude();
    let still = "bark: bark's server is still in /home/you/.codex/config.toml\n";
    parts.says("codex", "remove", 1, "", still);
    let (shown, faults, code) = parts.run(&["--remove"]);
    assert_eq!(
        (shown, faults.as_str(), code),
        (gone("claude"), still, Some(1))
    );

    // One that something ended is no part that is done.
    let parts = only_claude();
    parts.does("claude", "remove", "echo half\nkill -KILL $$\n");
    let (shown, faults, code) = parts.run(&["--remove"]);
    assert_eq!(shown, "half\n");
    let ended = "bark: `bark-claude` was ended before it was done, by signal 9\n";
    assert_eq!((faults.as_str(), code), (ended, Some(1)));
}

/// With a name it is that part alone, and nothing is asked: whoever names one has read its plan. The line about
/// how to go on comes from bark, with the name in it.
#[test]
fn by_name_it_is_one_part_and_no_question() {
    let parts = all_new();
    let (shown, faults, code) = parts.run(&["codex"]);
    let last = "`bark setup codex --write` adds what is missing, and `bark setup codex --remove` takes it out \
        again.\n";
    assert_eq!(shown, format!("{}\n{last}", plan("codex")));
    assert_eq!((faults.as_str(), code), ("", Some(0)));
    assert_eq!(parts.kept(), record(&[("codex", "not_in")]));

    let seen = parts.at_terminal(&["codex", "--write"], None);
    assert_eq!(seen.terminal, added("codex"));
    assert_eq!(seen.status.code(), Some(0));
    assert_eq!(parts.kept(), record(&[("codex", "in")]));

    // Nothing to do is one line, without the line about how to go on.
    let (shown, _, code) = parts.run(&["codex"]);
    assert_eq!((shown, code), (is_in("codex"), Some(0)));

    // How it ends is the part's own word, as before. After a fault it is asked how it stands now.
    parts.says("codex", "write", 7, "", "bark: no\n");
    parts.says("codex", "plan", 0, &plan("codex"), "");
    parts.does("codex", "write", "");
    let (_, faults, code) = parts.run(&["codex", "--write"]);
    assert_eq!((faults.as_str(), code), ("bark: no\n", Some(7)));
    assert_eq!(parts.kept(), record(&[("codex", "in")]));
    assert_eq!(parts.calls("codex")[3..], ["write", "plan"]);
    parts.says("codex", "remove", 0, &removed("codex"), "");
    let (shown, _, code) = parts.run(&["codex", "--remove"]);
    assert_eq!((shown, code), (removed("codex"), Some(0)));
    assert_eq!(parts.kept(), record(&[("codex", "not_wanted")]));

    // Without the agent program and with nothing of bark there, the part says so, and that is no fault. Somebody
    // said that they do not want it.
    fs::remove_file(parts.record()).unwrap();
    parts.is_not_found("codex");
    let (shown, faults, code) = parts.run(&["codex", "--remove"]);
    assert_eq!(
        (shown, faults.as_str(), code),
        (nothing("codex"), "", Some(0))
    );
    assert_eq!(parts.kept(), record(&[("codex", "not_wanted")]));

    // Something ended it after it had put bark in: how it stands is asked again, as without a name.
    fs::remove_file(parts.record()).unwrap();
    parts.is_new("codex");
    parts.does(
        "codex",
        "write",
        "echo 3 > \"$dir/plan.code\"\nkill -KILL $$\n",
    );
    let (shown, faults, code) = parts.run(&["codex", "--write"]);
    let ended = "bark: `bark-codex` was ended before it was done, by signal 9\n";
    assert_eq!(
        (shown.as_str(), faults.as_str(), code),
        ("", ended, Some(1))
    );
    assert_eq!(parts.kept(), record(&[("codex", "in")]));

    // Nobody else was asked anything.
    assert!(parts.calls("claude").is_empty());
    assert!(parts.calls("agy").is_empty());
}

/// What setup learned of each agent program is kept in one small file, for `bark status`. Private, whole or not
/// there, and a file that is not what bark wrote is as no file.
#[test]
fn what_it_learned_is_kept_for_the_status() {
    let parts = Parts::new(&["claude", "codex", "agy"]);
    parts.is_in("claude");
    parts.is_new("codex");
    parts.is_not_found("agy");
    parts.run(&[]);
    let first = record(&[("claude", "in"), ("codex", "not_in"), ("agy", "not_found")]);
    assert_eq!(parts.kept(), first);
    let mode = fs::metadata(parts.record()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(
        fs::read_dir(parts.path("data")).unwrap().count(),
        1,
        "nothing beside it"
    );

    // Whoever took bark out does not want it: looking again does not change that. Only adding it does.
    parts.run(&["--remove"]);
    let out = record(&[
        ("claude", "not_wanted"),
        ("codex", "not_wanted"),
        ("agy", "not_found"),
    ]);
    assert_eq!(parts.kept(), out);
    parts.run(&[]);
    assert_eq!(parts.kept(), out);
    parts.run(&["claude"]);
    assert_eq!(parts.kept(), out);
    // Or if somebody put it back by hand, and setup finds it there.
    parts.is_in("claude");
    parts.run(&[]);
    assert_eq!(parts.kept()["agents"]["claude"], "in");
    parts.run(&["--write"]);
    let all_in = record(&[("claude", "in"), ("codex", "in"), ("agy", "not_found")]);
    assert_eq!(parts.kept(), all_in);

    // A look never takes away that bark is in: it may be from a shell that does not find the agent program, or the
    // plan may only renew something. Neither does a `--write` that failed: an older bark may still be there.
    for code in [0, 4] {
        parts.says("codex", "plan", code, &plan("codex"), "");
        parts.run(&[]);
        parts.run(&["codex"]);
        assert_eq!(parts.kept(), all_in, "{code}");
    }
    parts.says("codex", "plan", 0, &plan("codex"), "");
    parts.says("codex", "write", 1, "", "bark: no\n");
    parts.does("codex", "write", "");
    for args in [&["--write"][..], &["codex", "--write"]] {
        parts.run(args);
        assert_eq!(parts.kept(), all_in);
    }
    // But who took it out, and then has it added, wants it: `bark status` is to say that it is missing.
    let not_wanted = record(&[("codex", "not_wanted")]).to_string();
    fs::write(parts.record(), not_wanted).unwrap();
    parts.run(&["codex", "--write"]);
    assert_eq!(parts.kept(), record(&[("codex", "not_in")]));
    parts.is_new("codex");
    parts.run(&["--write"]);
    assert_eq!(parts.kept(), all_in);

    // A file that bark did not write, or a later bark: as none, and written anew.
    for other in [
        "",
        "{",
        "[]",
        r#"{"version": 2, "agents": {"codex": "not_wanted"}}"#,
    ] {
        fs::write(parts.record(), other).unwrap();
        parts.run(&[]);
        assert_eq!(parts.kept(), all_in, "{other:?}");
    }
    // A word or a name that it does not know says nothing here, and stays: it may be of a bark that knows more.
    let odd =
        r#"{"version": 1, "agents": {"codex": "not_wanted", "claude": "maybe", "zebra": "in"}}"#;
    fs::write(parts.record(), odd).unwrap();
    parts.says("codex", "plan", 0, &plan("codex"), "");
    parts.run(&["agy"]);
    let mut kept: Value = serde_json::from_str(odd).unwrap();
    kept["agents"]["agy"] = "not_found".into();
    assert_eq!(parts.kept(), kept);
    parts.run(&["claude"]);
    assert_eq!(parts.kept()["agents"]["claude"], "in");

    // Where it cannot be kept, setup says so and ends as it would have.
    fs::remove_file(parts.record()).unwrap();
    fs::create_dir(parts.record()).unwrap();
    let (shown, faults, code) = parts.run(&["claude"]);
    assert_eq!((shown, code), (is_in("claude"), Some(0)));
    let start = format!(
        "bark: cannot keep in {} what setup found: ",
        parts.record().display()
    );
    assert!(faults.starts_with(&start), "{faults}");
    assert_eq!(faults.lines().count(), 1, "{faults}");
    // Once, also when there is more than one word to keep.
    let (_, faults, _) = parts.run(&[]);
    assert_eq!(faults.lines().count(), 1, "{faults}");
    // And leaves nothing of the try.
    assert_eq!(fs::read_dir(parts.path("data")).unwrap().count(), 1);
}

/// Another setup may run at the same time, and somebody may stop this one. So each word is kept as soon as it is
/// known, and nothing else of the file changes with it.
#[test]
fn each_word_is_kept_at_once_and_alone() {
    let parts = all_new();
    let other = record(&[("codex", "in"), ("agy", "not_wanted")]);
    let meanwhile = format!("echo '{other}' > '{}'\n", parts.record().display());
    parts.does("claude", "write", &meanwhile);
    parts.run(&["claude", "--write"]);
    let all = record(&[("claude", "in"), ("codex", "in"), ("agy", "not_wanted")]);
    assert_eq!(parts.kept(), all);

    // Also a word of a bark that knows one more.
    fs::write(parts.record(), record(&[("dog", "in")]).to_string()).unwrap();
    parts.run(&["codex"]);
    let kept = record(&[("dog", "in"), ("codex", "not_in")]);
    assert_eq!(parts.kept(), kept);

    // Stopped while the second part works.
    let parts = all_new();
    parts.does("codex", "write", "kill -KILL $PPID\n");
    let ran = run(&mut parts.command(&["--write"]));
    assert_eq!(ran.status.code(), None, "{ran:?}");
    let all = record(&[("claude", "in"), ("codex", "not_in"), ("agy", "not_in")]);
    assert_eq!(parts.kept(), all);
}

/// A part can have something to take out where its agent program is not on this computer. Then it says after `--write` that nothing
/// of bark is there: no fault, and not that bark is in.
#[test]
fn what_only_went_out_where_no_agent_program_is_does_not_count_as_in() {
    let goes = "bark has a rule in Antigravity that has to go.\n";
    let went = "The rule is out. bark finds no Antigravity. Nothing else changed.\n";
    let only_goes = |parts: &Parts| {
        parts.is_not_found("agy");
        parts.says("agy", "plan", 0, goes, "");
        parts.says("agy", "write", 4, went, "");
    };
    // An older bark may still be in, which a shell without the agent program cannot renew. And whoever took bark out wants it again.
    for (before, after) in [
        (None, "not_found"),
        (Some("in"), "in"),
        (Some("not_found"), "not_found"),
        (Some("not_wanted"), "not_found"),
    ] {
        let parts = Parts::new(&["agy"]);
        only_goes(&parts);
        if let Some(before) = before {
            fs::write(parts.record(), record(&[("agy", before)]).to_string()).unwrap();
        }
        let ended = parts.run(&["agy", "--write"]);
        assert_eq!(ended, (went.into(), String::new(), Some(0)));
        assert_eq!(parts.kept(), record(&[("agy", after)]), "{before:?}");
    }
    // Together with one that bark goes into.
    let parts = Parts::new(&["claude", "agy"]);
    parts.is_new("claude");
    only_goes(&parts);
    let (said, faults, code) = parts.run(&["--write"]);
    assert_eq!((faults.as_str(), code), ("", Some(0)), "{said}");
    assert!(said.contains(went), "{said}");
    assert!(said.ends_with("\nbark is in Claude Code now.\n"), "{said}");
    let all = record(&[("claude", "in"), ("agy", "not_found")]);
    assert_eq!(parts.kept(), all);
    // And with another one of that kind: then bark is in nowhere, and nothing is left to say.
    let parts = Parts::new(&["claude", "agy"]);
    only_goes(&parts);
    parts.says("claude", "plan", 0, "A rule has to go.\n", "");
    parts.says("claude", "write", 4, "It is out.\n", "");
    let (said, faults, code) = parts.run(&["--write"]);
    assert_eq!((faults.as_str(), code), ("", Some(0)), "{said}");
    assert!(said.ends_with(&format!("{went}\n")), "{said:?}");
    let all = record(&[("claude", "not_found"), ("agy", "not_found")]);
    assert_eq!(parts.kept(), all);
}

/// Somebody may press keys while bark still asks the parts. That is no answer to a question that was not there.
#[test]
fn what_was_typed_before_the_question_is_no_answer() {
    let parts = only_claude();
    parts.does("claude", "plan", "sleep 2\n");
    let terminal = Terminal::new();
    let mut command = parts.command(&["--write"]);
    terminal.gives(&mut command);
    let early = ("bark: waiting for bark-claude\n", "y\n");
    let seen = terminal.run(&mut command, &[early, (ASKS, "n\n")]);
    assert!(
        seen.terminal.ends_with("n\n\nNothing changed.\n"),
        "{seen:?}"
    );
    assert_eq!(seen.status.code(), Some(1));
    assert_eq!(parts.calls("claude"), ["plan"]);
}

/// The yes was for what was shown. A plan may be another one by the time that its part is started: somebody else
/// changed something, or the part before it did.
#[test]
fn a_plan_that_changed_after_the_yes_is_not_carried_out() {
    let parts = all_new();
    parts.does(
        "claude",
        "write",
        "echo 'more' >> \"$dir/../codex/plan.out\"\necho 3 > \"$dir/../agy/plan.code\"\n\
        echo 'bark is already in Antigravity.' > \"$dir/../agy/plan.out\"\n",
    );
    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    let (_, after) = seen.terminal.split_once("[y/N] y\n\n").unwrap();
    let expected = format!(
        "== Claude Code\n\n{}\n== Codex\n\nbark leaves Codex out: its plan has changed since it was shown, so \
        nothing changed there. `bark setup codex` shows the new one\n\n== Antigravity\n\n{}\n\
        bark is in Claude Code and Antigravity now. Setup could not finish in Codex: its reason is above.\n",
        added("claude"),
        is_in("agy")
    );
    assert_eq!(after, expected);
    assert_eq!(seen.status.code(), Some(1));
    for word in ["codex", "agy"] {
        assert_eq!(parts.calls(word), ["plan", "plan"], "{word}");
    }
    let all = record(&[("claude", "in"), ("codex", "not_in"), ("agy", "in")]);
    assert_eq!(parts.kept(), all);

    // Beside one that failed: only that one is to be mended, and written without a look.
    let parts = all_new();
    let more = "echo 'more' >> \"$dir/../codex/plan.out\"\n";
    parts.does("claude", "write", more);
    parts.says("claude", "write", 1, "", "bark: no\n");
    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    let sum = "\n\nbark is in Antigravity now. Setup could not finish in Claude Code and Codex: their reasons are \
        above. When that is mended, `bark setup claude --write` finishes it.\n";
    assert!(seen.terminal.ends_with(sum), "{seen:?}");

    // Or it cannot say any more what it would do.
    let parts = only_claude();
    let once = "[ ! -e \"$dir/asked\" ] || { echo 'bark: no' >&2; exit 1; }\n: > \"$dir/asked\"\n";
    parts.does("claude", "plan", once);
    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    assert!(
        seen.terminal
            .ends_with("y\n\nbark leaves Claude Code out: no\n"),
        "{seen:?}"
    );
    assert_eq!(seen.status.code(), Some(1));
    assert_eq!(parts.calls("claude"), ["plan", "plan"]);

    // Or its agent program is gone.
    let parts = only_claude();
    let once = "[ ! -e \"$dir/asked\" ] || exit 4\n: > \"$dir/asked\"\n";
    parts.does("claude", "plan", once);
    let seen = parts.at_terminal(&["--write"], Some("y\n"));
    let gone = "y\n\nbark leaves Claude Code out: `claude` is not on the PATH any more, so nothing changed there\n";
    assert!(seen.terminal.ends_with(gone), "{seen:?}");
    assert_eq!(seen.status.code(), Some(1));
    assert_eq!(parts.calls("claude"), ["plan", "plan"]);
}

/// Whoever reads along may go away, as `head` does. What was begun is done to its end all the same: also what goes
/// wrong meanwhile, and what bark says of it, stops nothing.
#[test]
fn a_reader_that_goes_away_stops_nothing_half_way() {
    let away = |parts: &Parts, args: &[&str], both: bool| {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut command = parts.command(args);
        command.stdin(Stdio::null());
        match both {
            true => command.stderr(writer.try_clone().unwrap()),
            false => command.stderr(Stdio::null()),
        };
        let mut child = command.stdout(writer).spawn().unwrap();
        bark_testkit::process::ended(&mut child);
    };
    for both in [false, true] {
        let parts = all_new();
        // Each word that cannot be kept is one more thing to say.
        parts.does("claude", "write", "kill -KILL $$\n");
        away(&parts, &["--write"], both);
        assert_eq!(parts.calls("claude"), ["plan", "write", "plan"], "{both}");
        for word in ["codex", "agy"] {
            assert_eq!(parts.calls(word), ["plan", "write"], "{word}, {both}");
        }
        assert_eq!(parts.kept()["agents"]["agy"], "in", "{both}");

        let parts = all_new();
        parts.does("claude", "remove", "kill -KILL $$\n");
        away(&parts, &["--remove"], both);
        for word in ["claude", "codex", "agy"] {
            assert_eq!(parts.calls(word), ["remove"], "{word}, {both}");
        }

        // Nor where the words cannot be kept.
        let parts = all_new();
        fs::create_dir_all(parts.record()).unwrap();
        away(&parts, &["--write"], both);
        for word in ["claude", "codex", "agy"] {
            assert_eq!(parts.calls(word), ["plan", "write"], "{word}, {both}");
        }
    }
}

/// A part may end with a fault though bark is in, as when its node did not start. Then the last sentence points at
/// the reason: "bark is in all of them" and an end with 1 would leave somebody to guess.
#[test]
fn the_sum_points_at_a_fault_also_where_bark_is_in() {
    let parts = all_new();
    let why = "bark: the node did not start\n";
    parts.says("claude", "write", 1, "", why);
    let (shown, faults, code) = parts.run(&["--write"]);
    let sum = "bark is in Claude Code, Codex and Antigravity now. In Claude Code not all went well: its reason is \
        above.\n";
    assert!(shown.ends_with(&format!("\n\n{sum}")), "{shown}");
    assert_eq!((faults.as_str(), code), (why, Some(1)));

    // Two of them, and one where it is not in: it was ended, and cannot say how it stands either.
    let parts = all_new();
    parts.says("claude", "write", 1, "", why);
    parts.says("agy", "write", 1, "", why);
    let ended = "echo 'bark: no' > \"$dir/plan.err\"\necho 1 > \"$dir/plan.code\"\nkill -KILL $$\n";
    parts.does("codex", "write", ended);
    let (shown, faults, code) = parts.run(&["--write"]);
    let sum = "bark is in Claude Code and Antigravity now. Setup could not finish in Codex: its reason is above. \
        When that is mended, `bark setup codex --write` finishes it. In Claude Code and Antigravity not all went well: their \
        reasons are above.\n";
    assert!(shown.ends_with(&format!("\n\n{sum}")), "{shown}");
    let by_signal = "bark: `bark-codex` was ended before it was done, by signal 9\n";
    assert_eq!((faults, code), (format!("{why}{by_signal}{why}"), Some(1)));
}

/// Of an agent program that bark is in, `bark status` says so for as long as its sessions stop at a question when they get a file.
/// The part says that in one word. What it says else, or an older one says, is nothing.
#[test]
fn status_says_where_a_received_file_leads_to_a_question() {
    let parts = Parts::new(&["claude", "codex", "agy"]);
    // A node takes no folder that others may write.
    for folder in ["config", "data", "runtime"] {
        fs::set_permissions(parts.path(folder), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut node = Command::new(parts.bark());
    let environment = |command: &mut Command| {
        let set = parts.command(&[]);
        command.env_clear();
        for (name, value) in set.get_envs() {
            command.env(name, value.unwrap());
        }
    };
    environment(&mut node);
    let mut node = node.arg("node").stderr(Stdio::null()).spawn().unwrap();
    let last = || {
        let mut command = Command::new(parts.bark());
        environment(&mut command);
        let ran = run(command.arg("status"));
        ran.status.success().then(|| {
            let said = String::from_utf8(ran.stdout).unwrap();
            let (_, last) = said.split_once("\nQueued: nothing\n").expect(&said);
            last.to_owned()
        })
    };
    bark_testkit::wait::poll_until("the node answers", || last().is_some());
    let says = |word: &str, said: &str, code: u8| parts.reads(word, said, code);
    let no_rule = "Claude Code will ask you before a session reads a file that another agent sent. `bark setup claude --write` \
        adds the rule that is missing.\n";
    let asks = "Antigravity may ask you before a session reads a file that another agent sent. `bark setup agy` says why.\n";
    let goes = "Antigravity has a rule of bark's that may let sessions read more than the files that other agents sent. `bark setup \
        agy` shows it, and `bark setup agy --write` takes it out or says why it cannot.\n";
    for (claude, agy, expected) in [
        (
            ("no rule\n", 0),
            ("asks\n", 0),
            format!("\n{no_rule}{asks}"),
        ),
        (("no rule\n", 0), ("free\n", 0), format!("\n{no_rule}")),
        (("free\n", 0), ("has to go\n", 0), format!("\n{goes}")),
        (("\n", 0), ("", 0), String::new()),
        (("no rule\n", 1), ("zebra\n", 0), String::new()),
        (("no rule\nfree\n", 0), ("no rules\n", 0), String::new()),
    ] {
        says("claude", claude.0, claude.1);
        says("agy", agy.0, agy.1);
        assert_eq!(last().unwrap(), expected, "{claude:?} {agy:?}");
    }
    // Codex does not ask, so its part is not asked.
    assert!(!parts.calls("codex").iter().any(|call| call == "reads"));
    node.kill().unwrap();
    node.wait().unwrap();
}
