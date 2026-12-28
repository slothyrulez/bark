//! One session of an agent program with many, `session::session`, with stand-ins for bark's server and for the program that waits
//! for mail. A test here stands for the plugin. With the real ones it is tried in `crates/bark/tests/opencode.rs`.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use bark_client::session::session_with;
use serde_json::{Value, json};
use tempfile::TempDir;

/// Between two lines about the same mail.
const MINUTE: Duration = Duration::from_millis(400);
const SOON: Duration = Duration::from_secs(20);

/// It writes down what it gets once it is there.
const BARK: &str = r#"#!/bin/sh
read -r hello
echo '{"jsonrpc":"2.0","id":"start","result":{}}'
while read -r line; do echo "$line" >> "$0.log"; done
"#;

/// There is mail, unless the file `none` says something else. It gets the word that the session has the line, and the node never
/// hears so.
const WAITS: &str = r#"#!/bin/sh
case "$*" in *" unread "*) echo asks >> "$0.log"; . "$0.unread"; exit ;; esac
case "$*" in *--gave-up*) echo 'gave up' >> "$0.log"; read -r word; exit 1 ;; esac
echo start >> "$0.log"
[ -e "$0.none" ] || echo 'bark: a line'
read -r word && echo "$word" >> "$0.log"
echo end >> "$0.log"
exit 1
"#;

/// It becomes the session when a test here starts it as one. Else it does nothing.
#[test]
#[ignore = "the others start it"]
fn a_session() {
    let named = |name| std::env::var_os(name).map(PathBuf::from);
    if let (Some(bark), Some(waits)) = (named("SESSION_BARK"), named("SESSION_WAITS")) {
        session_with(&bark, "zebra", &waits, MINUTE).unwrap();
    }
}

struct Session {
    folder: TempDir,
    child: Child,
    input: ChildStdin,
    lines: Receiver<Value>,
}

impl Session {
    /// One that has mail, or none.
    fn new(has_mail: bool) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (bark, waits) = (folder.path().join("bark"), folder.path().join("waits"));
        write_program(&bark, BARK);
        write_program(&waits, WAITS);
        if !has_mail {
            fs::write(folder.path().join("waits.none"), "").unwrap();
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_session", "--ignored", "--nocapture"])
            .env("SESSION_BARK", bark)
            .env("SESSION_WAITS", waits)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (says, lines) = channel();
        let out = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                // The harness says something too, and may begin a line that this one ends.
                let Some(start) = line.find('{') else {
                    continue;
                };
                let line = serde_json::from_str(&line[start..]).unwrap();
                if says.send(line).is_err() {
                    break;
                }
            }
        });
        let input = child.stdin.take().unwrap();
        let mut session = Self {
            folder,
            child,
            input,
            lines,
        };
        // Else one that waits is started at once, only to say that it is there.
        session.write(&json!({"version": 1, "wakes": false}));
        assert_eq!(session.line(), json!({"version": 1}));
        session
    }

    fn write(&mut self, line: &Value) {
        writeln!(self.input, "{line}").unwrap();
    }

    #[track_caller]
    fn line(&self) -> Value {
        self.lines.recv_timeout(SOON).expect("it says nothing")
    }

    /// Until bark has heard it.
    #[track_caller]
    fn cancels(&mut self, call: u64) {
        self.write(&json!({"cancel": call}));
        let params = json!({"requestId": call});
        let method = "notifications/cancelled";
        let cancel = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.until("bark", &cancel.to_string(), 1);
    }

    /// How often this program wrote this line down.
    fn count(&self, program: &str, line: &str) -> usize {
        let log = fs::read_to_string(self.folder.path().join(format!("{program}.log")));
        let log = log.unwrap_or_default();
        log.lines().filter(|it| *it == line).count()
    }

    #[track_caller]
    fn until(&self, program: &str, line: &str, times: usize) {
        let until = Instant::now() + SOON;
        while self.count(program, line) != times {
            assert!(Instant::now() < until, "not {times} times: {line}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// By another process: whatever the tests beside it start at that moment would keep the file open, and Linux starts no file that
/// somebody writes to.
fn write_program(to: &Path, text: &str) {
    let mut sh = Command::new("sh");
    sh.args(["-c", r#"printf %s "$1" > "$0" && chmod 755 "$0""#]);
    assert!(sh.arg(to).arg(text).status().unwrap().success());
}

/// The session has each line, and no word of that reaches the node. Each may have been a turn that somebody pays for, so the
/// third is the last, and others hear that nothing wakes the session. Only a turn that bark did not start begins it anew.
#[test]
fn after_three_lines_without_a_word_it_gives_up_until_the_session_has_a_turn() {
    let mut session = Session::new(true);
    let mut mails = 0;
    for round in 1..=2 {
        let mut last: Option<Instant> = None;
        for turn in 1..=3 {
            session.write(&json!({"wait": true}));
            mails += 1;
            let line = session.line();
            assert_eq!(line, json!({"mail": mails, "line": "bark: a line"}));
            if let Some(last) = last {
                assert!(last.elapsed() >= MINUTE, "{turn}: {:?}", last.elapsed());
            }
            // Before the answer: the time begins when that is read, which may be at once.
            last = Some(Instant::now());
            session.write(&json!({"told": mails}));
            session.until("waits", "taken", mails);
        }
        // Also when no window shows it for a while.
        for time in 1..=2 {
            session.write(&json!({"wait": true}));
            session.until("waits", "gave up", 2 * (round - 1) + time);
            let more = session.lines.recv_timeout(MINUTE * 3);
            assert_eq!(more.ok(), None, "it goes on");
            session.write(&json!({"wait": false}));
        }
        session.write(&json!({"wait": false, "turn": true}));
    }
}

/// Else it would hear of mail that the session gets in its turn anyway, and that would start another one.
#[test]
fn nobody_waits_any_more_when_the_session_may_not_be_woken() {
    let mut session = Session::new(false);
    for time in 1..=2 {
        session.write(&json!({"wait": true}));
        session.until("waits", "start", time);
        assert_eq!(session.count("waits", "end"), time - 1);
        session.write(&json!({"wait": false}));
        session.until("waits", "end", time);
    }
}

#[test]
fn bark_hears_that_a_call_is_cancelled() {
    let mut session = Session::new(false);
    session.write(&json!({"call": 7, "tool": "send", "input": {}}));
    session.cancels(7);
}

const SAYS: &str = r#"echo '{"text":"bark: 1 unread","once":"bark: you are web now","later":1}'"#;
const SAYS_EXIT: &str = r#"echo '{"text":"bark: 1 unread"}'; exit 1"#;

/// The node takes the word for a session only from a program below it, so one is started to ask, and it may fail in any way. The
/// plugin holds the prompt of its user back meanwhile, so it always gets an answer.
#[test]
fn a_prompt_gets_an_answer_whatever_becomes_of_the_program_that_asks() {
    let mut session = Session::new(false);
    let nothing = |prompt: u64| json!({"answer": prompt});
    let said = |prompt: u64| json!({"answer": prompt, "text": "bark: 1 unread", "once": "bark: you are web now"});
    for (prompt, (does, answer)) in (1..).zip([
        (SAYS, said as fn(u64) -> Value),
        ("", nothing),
        ("echo; echo", nothing),
        ("echo 'bark: 1 unread'", nothing),
        (r#"echo '{"text":7,"once":{}}'"#, nothing),
        (SAYS_EXIT, nothing),
        (r"printf '\377\n'", nothing),
        ("exec sleep 60", nothing),
        (SAYS, said),
    ]) {
        fs::write(session.folder.path().join("waits.unread"), does).unwrap();
        session.write(&json!({"prompt": prompt}));
        assert_eq!(session.line(), answer(prompt), "{does}");
        session.until("waits", "asks", prompt.try_into().unwrap());
    }
    fs::remove_file(session.folder.path().join("waits")).unwrap();
    session.write(&json!({"prompt": 100}));
    assert_eq!(session.line(), nothing(100));
}

/// One that hangs holds nothing else back.
#[test]
fn a_call_goes_on_while_a_prompt_waits_for_its_answer() {
    let mut session = Session::new(false);
    fs::write(session.folder.path().join("waits.unread"), "exec sleep 10").unwrap();
    session.write(&json!({"prompt": 1}));
    session.until("waits", "asks", 1);
    let begun = Instant::now();
    session.cancels(7);
    let took = begun.elapsed();
    assert!(took < Duration::from_secs(3), "{took:?}");
    assert_eq!(session.lines.try_recv().ok(), None);
}
