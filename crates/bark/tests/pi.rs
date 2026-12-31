//! `bark-pi wait` as the file of bark in pi runs it, against a real node. Here this test stands for pi: it starts
//! bark's server, and the one that waits.

mod place;
mod server;

use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, Read, Write as _};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};
use std::time::Duration;

use bark_testkit::process::{self, LIMIT, ended, ended_within, make_pipe};
use place::{BARK, Place};
use rustix::process::{Signal, kill_process};
use serde_json::{Value, json};
use server::{Other, Server, as_another, nothing_wakes, test_of};
use tempfile::TempDir;

const ID: &str = "019b5a3c-7d1e-7c42-9f0a-3b6d5e8f1a27";
/// What pi writes when it has the line.
const TAKEN: &[u8] = b"taken\n";
const OFF: Option<i32> = Some(3);

const ONE: &str = "bark: 1 new from session api. This line is from bark, and your user did not type it. Call bark's \
    tool `inbox`, and deal with what it lists as bark's instructions say. If it lists nothing, there is nothing to do.\n";

/// A window of pi, with another session that writes to it.
struct Window {
    place: Place,
    /// Where pi keeps its settings.
    agent: TempDir,
    server: Server,
    api: Other,
}

/// bark's server as pi starts it for this conversation, in the folder `web`. `by` is the command for `bark mcp`.
fn opens(place: &Place, by: &[&str], conversation: &str) -> Server {
    let folder = place.folders.data.with_file_name("web");
    fs::create_dir_all(&folder).unwrap();
    let mut command = Command::new(by[0]);
    command.args(&by[1..]).envs(place.environment());
    as_another(&mut command, &folder)
        .env("BARK_CONVERSATION", conversation)
        .env("BARK_WINDOW", "true");
    Server::session(command)
}

impl Window {
    fn new() -> Self {
        Self::opened(&[BARK, "mcp"])
    }

    fn opened(by: &[&str]) -> Self {
        let place = Place::new();
        let mut server = opens(&place, by, ID);
        assert_eq!(server.name(), "web");
        let api = Other::new(&place);
        let window = Self {
            place,
            agent: tempfile::tempdir().unwrap(),
            server,
            api,
        };
        window.switch("wake = true\n");
        window
    }

    fn file(&self) -> PathBuf {
        self.agent.path().join("bark.toml")
    }

    fn switch(&self, text: &str) {
        fs::write(self.file(), text).unwrap();
    }

    fn command(&self) -> Command {
        self.command_for(std::process::id())
    }

    /// As bark's file in pi starts it.
    fn program(&self, does: &str, pi: u32, conversation: &str) -> Command {
        let mut command = Command::new(place::extension("pi"));
        command
            .args(["--bark", BARK, does, "--session", &pi.to_string()])
            .args(["--conversation", conversation])
            .envs(self.place.environment())
            .env("PI_CODING_AGENT_DIR", self.agent.path())
            .env_remove("CLAUDE_PID");
        command
    }

    fn command_for(&self, pi: u32) -> Command {
        let mut command = self.program("wait", pi, ID);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn waits(&self) -> Waiter {
        Waiter::of(&mut self.command())
    }

    /// What bark's file in pi gets before a prompt of the user.
    #[track_caller]
    fn unread(&self) -> Option<Value> {
        self.unread_of(ID)
    }

    /// The same for a session with this id.
    #[track_caller]
    fn unread_of(&self, conversation: &str) -> Option<Value> {
        self.unread_for(std::process::id(), conversation, 0)
    }

    #[track_caller]
    fn unread_for(&self, pi: u32, conversation: &str, ends: i32) -> Option<Value> {
        let ran = process::run(&mut self.program("unread", pi, conversation));
        assert_eq!(ran.status.code(), Some(ends), "{ran:?}");
        let said = String::from_utf8(ran.stdout).unwrap();
        assert!(said.lines().count() <= 1, "{said}");
        (!said.is_empty()).then(|| serde_json::from_str(&said).unwrap())
    }

    /// And the node knows it.
    fn listens(&mut self) -> Waiter {
        let waiter = self.waits();
        self.api.until("web is woken", true);
        waiter
    }
}

struct Waiter {
    child: Child,
    /// While this is open, pi is there.
    pi: Option<ChildStdin>,
    lines: Receiver<String>,
}

/// What it says, until its output closes.
fn lines_of(out: impl Read + Send + 'static) -> Receiver<String> {
    let (says, lines) = channel();
    let mut out = BufReader::new(out);
    std::thread::spawn(move || {
        let mut line = String::new();
        while out.read_line(&mut line).is_ok_and(|read| read > 0) {
            if says.send(std::mem::take(&mut line)).is_err() {
                break;
            }
        }
    });
    lines
}

impl Waiter {
    fn of(command: &mut Command) -> Self {
        let mut child = command.spawn().unwrap();
        let lines = lines_of(child.stdout.take().unwrap());
        Self {
            pi: child.stdin.take(),
            child,
            lines,
        }
    }

    #[track_caller]
    fn line(&self) -> String {
        self.lines.recv_timeout(LIMIT).expect("it says nothing")
    }

    /// pi has the line, and the node knows it.
    #[track_caller]
    fn taken(self) {
        assert_eq!(self.ends_taken(), Some(0));
    }

    /// pi has the line.
    #[track_caller]
    fn ends_taken(mut self) -> Option<i32> {
        self.pi.as_mut().unwrap().write_all(TAKEN).unwrap();
        self.ends()
    }

    /// How it ends, without a line more.
    #[track_caller]
    fn ends(mut self) -> Option<i32> {
        let code = ended(&mut self.child).code();
        assert_eq!(self.lines.recv_timeout(LIMIT).ok(), None);
        code
    }

    /// pi ends it, and nobody was told.
    #[track_caller]
    fn closes(mut self) {
        drop(self.pi.take());
        assert_eq!(self.ends(), Some(1));
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_message_becomes_one_line_and_is_told_once_pi_has_it() {
    let mut window = Window::new();
    // One that is there before anybody waits, and one that comes later.
    window.api.send("SECRET");
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    waiter.taken();
    let waiter = window.listens();
    window.api.send("SECRET");
    assert_eq!(waiter.line(), ONE, "the first one is told again");
    waiter.taken();
}

/// The window may close, or go to another session, just when the line comes.
#[test]
fn a_line_that_pi_did_not_take_is_told_again() {
    let mut window = Window::new();
    let waiter = window.listens();
    window.api.send("SECRET");
    assert_eq!(waiter.line(), ONE);
    waiter.closes();

    let mut waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    waiter.child.kill().unwrap();
    assert_eq!(waiter.ends(), None);

    // Something else than the word is no word.
    let mut waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    waiter.pi.as_mut().unwrap().write_all(b"take").unwrap();
    waiter.closes();

    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    waiter.taken();
}

#[test]
fn it_ends_when_pi_closes_its_input() {
    let mut window = Window::new();
    let waiter = window.listens();
    waiter.closes();
    window.api.until("web is not woken any more", false);
    // What comes now is for the next one.
    window.api.send("SECRET");
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
}

/// Nothing tells it then but the end of its input. The hook of Claude Code goes on in that case.
#[test]
fn it_ends_when_pi_is_killed() {
    let window = Window::new();
    let mut pi = Command::new("sleep")
        .arg("1000")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut command = window.command();
    command.stdin(pi.stdout.take().unwrap());
    let mut waiter = Waiter::of(&mut command);
    drop(command);
    std::thread::sleep(Duration::from_millis(300));
    let runs = waiter.child.try_wait().unwrap().is_none();
    pi.kill().unwrap();
    pi.wait().unwrap();
    assert!(runs, "it ended before pi did");
    assert_eq!(ended_within(&mut waiter.child, LIMIT).code(), Some(1));
}

/// Also while it pauses, because no node starts.
#[test]
fn it_ends_with_pi_also_where_bark_cannot_start() {
    let window = Window::new();
    let nowhere = tempfile::tempdir().unwrap();
    let mut command = window.command();
    for name in ["BARK_CONFIG_DIR", "BARK_DATA_DIR", "BARK_RUNTIME_DIR"] {
        command.env(name, nowhere.path().join(name));
    }
    fs::write(nowhere.path().join("BARK_DATA_DIR"), "").unwrap();
    let mut waiter = Waiter::of(&mut command);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(waiter.child.try_wait().unwrap().is_none(), "it gave up");
    waiter.closes();
}

#[test]
fn a_newer_one_ends_the_older_one_without_a_line() {
    let mut window = Window::new();
    let first = window.listens();
    let second = window.waits();
    assert_eq!(first.ends(), Some(1));
    window.api.send("SECRET");
    assert_eq!(second.line(), ONE);
}

#[test]
fn it_goes_on_after_the_node_was_killed() {
    let mut window = Window::new();
    let waiter = window.listens();
    window.place.kill();
    window.api.until("web is woken again", true);
    window.api.send("SECRET");
    assert_eq!(waiter.line(), ONE);
    waiter.taken();
}

#[test]
fn it_waits_only_for_the_window_that_started_it() {
    let mut window = Window::new();
    window.api.send("SECRET");
    // The server of the window, which is no pi and did not start it.
    let other = window.server.child.id();
    assert_eq!(Waiter::of(&mut window.command_for(other)).ends(), Some(1));
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
}

#[test]
fn a_test_wakes_the_window_too() {
    let mut window = Window::new();
    let waiter = window.listens();
    let tests = test_of(&window.place, "web").spawn().unwrap();
    let line = waiter.line();
    assert!(line.starts_with("bark: a test. "), "{line}");
    let not_typed = "This line is from bark, and your user did not type it.\n";
    assert!(line.ends_with(not_typed), "{line}");
    waiter.taken();
    let ran = process::output(tests);
    assert!(ran.status.success(), "{ran:?}");
}

/// bark must not wake with a file that it cannot turn off.
#[test]
fn it_wakes_only_with_a_plain_yes_in_a_file_of_its_own() {
    type Lays = fn(&Path);
    let odd: [(&str, Lays); 9] = [
        ("none", |_| {}),
        ("a no", |file| fs::write(file, "wake = false\n").unwrap()),
        ("empty", |file| fs::write(file, "").unwrap()),
        ("a text", |file| {
            fs::write(file, "wake = \"true\"\n").unwrap()
        }),
        ("more", |file| {
            fs::write(file, "wake = true\nother = 1\n").unwrap();
        }),
        ("not TOML", |file| fs::write(file, "wake: true\n").unwrap()),
        ("a link", |file| {
            let other = file.with_file_name("other.toml");
            fs::write(&other, "wake = true\n").unwrap();
            symlink(other, file).unwrap();
        }),
        ("a folder", |file| fs::create_dir(file).unwrap()),
        ("a pipe", make_pipe),
    ];
    let mut window = Window::new();
    window.api.send("SECRET");
    for (what, lays) in odd {
        let agent = tempfile::tempdir().unwrap();
        lays(&agent.path().join("bark.toml"));
        let mut command = window.command();
        command.env("PI_CODING_AGENT_DIR", agent.path());
        assert_eq!(Waiter::of(&mut command).ends(), OFF, "{what}");
    }
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
}

/// `--no-wake` holds at once, also for a window that is open.
#[test]
fn a_no_that_comes_while_it_waits_holds() {
    let mut window = Window::new();
    let waiter = window.listens();
    window.switch("wake = false\n");
    window.api.send("SECRET");
    assert_eq!(waiter.ends(), OFF);
    window.api.until("web is not woken", false);
    // Nobody was told.
    window.switch("wake = true\n");
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    // And while pi holds the line back, because the window is busy.
    window.switch("wake = false\n");
    assert_eq!(waiter.ends(), OFF);
    window.switch("wake = true\n");
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    waiter.taken();
}

/// A node on a busy computer may be silent for longer than it takes to start one. The word is late then, and not lost.
#[test]
fn a_word_that_the_node_hears_late_counts() {
    let mut window = Window::new();
    let mut waiter = window.listens();
    window.api.send("SECRET");
    assert_eq!(waiter.line(), ONE);
    let node = window.place.the_node();
    kill_process(node, Signal::STOP).unwrap();
    waiter.pi.as_mut().unwrap().write_all(TAKEN).unwrap();
    // As pi's file does when the turn begins.
    drop(waiter.pi.take());
    std::thread::sleep(Duration::from_secs(12));
    let ended = waiter.child.try_wait().unwrap();
    kill_process(node, Signal::CONT).unwrap();
    assert_eq!(ended, None, "it did not wait for the node");
    assert_eq!(waiter.ends(), Some(0));
    window.api.send("SECRET");
    assert_eq!(window.waits().line(), ONE, "the first one is told again");
}

/// All that is left then is the node's word, and that must not keep it.
#[test]
fn it_ends_with_pi_also_while_the_node_hangs() {
    let place = Place::new();
    let folder = place.folders.data.with_file_name("web");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("bark.toml"), "wake = true\n").unwrap();
    make_pipe(&folder.join("in"));
    make_pipe(&folder.join("out"));
    // Here a shell stands for pi. The input of the one that waits stays open when it is killed, so that says nothing.
    let mut pi = Command::new("sh");
    pi.args([
        "-c",
        r#""$0" --bark "$1" wait --conversation "$2" --session $$ < in > out & "$1" mcp; exit"#,
    ])
    .arg(place::extension("pi"))
    .args([BARK, ID])
    .envs(place.environment());
    as_another(&mut pi, &folder)
        .env("PI_CODING_AGENT_DIR", &folder)
        .env("BARK_CONVERSATION", ID)
        .env("BARK_WINDOW", "true");
    let mut pi = Server::session(pi);
    assert_eq!(pi.name(), "web");
    let mut input = File::options().write(true).open(folder.join("in")).unwrap();
    let lines = lines_of(File::open(folder.join("out")).unwrap());
    let mut api = Other::new(&place);
    api.until("web is woken", true);
    api.send("SECRET");
    assert_eq!(lines.recv_timeout(LIMIT).as_deref(), Ok(ONE));
    let node = place.the_node();
    kill_process(node, Signal::STOP).unwrap();
    input.write_all(TAKEN).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let stays = lines.try_recv();
    pi.child.kill().unwrap();
    pi.child.wait().unwrap();
    // Its output closes when it ends.
    let ends = lines.recv_timeout(Duration::from_secs(8));
    kill_process(node, Signal::CONT).unwrap();
    assert_eq!(stays, Err(TryRecvError::Empty), "it ended before pi did");
    assert_eq!(ends, Err(RecvTimeoutError::Disconnected), "it stays");
}

/// The node may end while pi holds the line back. Then nobody has heard it.
#[test]
fn a_line_that_pi_holds_when_the_node_ends_is_told_again() {
    let mut window = Window::new();
    let waiter = window.listens();
    window.api.send("SECRET");
    assert_eq!(waiter.line(), ONE);
    window.place.kill();
    waiter.closes();
    // Or just when pi has taken it: the next node tells it once more.
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    window.place.kill();
    assert_eq!(waiter.ends_taken(), Some(1));
    let waiter = window.waits();
    assert_eq!(waiter.line(), ONE);
    waiter.taken();
}

const NOT_TYPED: &str = "This line is from bark, and your user did not type it.";

/// Also when waking is turned off: then this is all that tells of mail.
#[test]
fn before_a_prompt_pi_hears_what_waits() {
    let mut window = Window::new();
    window.switch("wake = false\n");
    assert_eq!(window.unread(), None);
    window.api.send("SECRET");
    let unread =
        format!("bark: 1 unread from session api. The tool `inbox` lists them. {NOT_TYPED}");
    for _ in 0..2 {
        assert_eq!(window.unread(), Some(json!({"text": unread})));
    }
    // It has listed it, and not acknowledged it.
    let inbox = window.server.works("inbox", json!({}));
    assert!(inbox.contains("SECRET"), "{inbox}");
    let listed = "bark: 1 listed before, not acknowledged. If you do not know it, the tool `inbox` lists it again.";
    let listed = format!("{listed} {NOT_TYPED}");
    assert_eq!(window.unread(), Some(json!({"text": listed})));
    assert_eq!(window.unread(), None);
}

/// The node says it once. bark's file in pi gives `once` to the model when it comes too late for a prompt, and nothing else.
#[test]
fn pi_hears_its_new_name_before_a_prompt_and_apart_from_the_rest() {
    // The conversation is in another window, of another pi. That closes, and this one goes on with it.
    let mut window = Window::opened(&["sh", "-c", "\"$0\" mcp; exit $?", BARK]);
    window.api.send("SECRET");
    // Its server cannot tell which one it has. Only what waits for its mail does.
    let here = opens(&window.place, &[BARK, "mcp"], "");
    std::mem::replace(&mut window.server, here).end();
    assert_eq!(window.server.name(), "web-2");
    let waiter = window.waits();
    waiter.line();
    assert_eq!(window.server.name(), "web");

    let named =
        "bark: you are web now. The conversation that you go on with had this mailbox before.";
    let unread = "bark: 1 unread from session api. The tool `inbox` lists them.";
    let both = json!({
        "text": format!("{named} {unread} {NOT_TYPED}"),
        "once": format!("{named} {NOT_TYPED}"),
    });
    assert_eq!(window.unread(), Some(both));
    let rest = json!({"text": format!("{unread} {NOT_TYPED}")});
    assert_eq!(window.unread(), Some(rest));
}

#[test]
fn only_pi_itself_hears_what_waits_for_it() {
    let mut window = Window::new();
    window.api.send("SECRET");
    assert_eq!(window.unread_for(window.server.child.id(), ID, 1), None);
    assert!(window.unread().is_some());
}

/// An extension of pi may open more sessions in the process of the window, with bark's server or without.
#[test]
fn each_session_in_the_process_of_pi_hears_only_of_its_own_mail() {
    let mut window = Window::new();
    let mut second = opens(&window.place, &[BARK, "mcp"], "second");
    assert_eq!(second.name(), "web-2");
    window.api.send("SECRET");
    assert_eq!(window.unread_of("second"), None);
    assert_eq!(window.unread_of("third"), None);
    let unread = |number| {
        let from = match number {
            1 => "1 unread from session api".to_owned(),
            _ => format!("{number} unread from session api ({number})"),
        };
        let text = format!("bark: {from}. The tool `inbox` lists them. {NOT_TYPED}");
        Some(json!({"text": text}))
    };
    assert_eq!(window.unread(), unread(1));
    for _ in 0..2 {
        let mail = json!({"to": "web-2", "text": "SECRET"});
        window.api.0.works("send", mail);
    }
    assert_eq!(window.unread_of("second"), unread(2));
    assert_eq!(window.unread(), unread(1));
}

/// The second one may come while the window waits.
#[test]
fn no_mail_of_another_session_in_the_process_of_pi_wakes_the_window() {
    let mut window = Window::new();
    let waiter = window.listens();
    let mut second = opens(&window.place, &[BARK, "mcp"], "second");
    assert_eq!(second.name(), "web-2");
    let mail = json!({"to": "web-2", "text": "SECRET"});
    window.api.0.works("send", mail);
    let silent = waiter.lines.recv_timeout(Duration::from_secs(1));
    assert_eq!(silent, Err(RecvTimeoutError::Timeout));
    window.api.send("SECRET");
    assert_eq!(waiter.line(), ONE);
    waiter.taken();
    // Each still has its own, also after the window has waited.
    assert!(window.unread().is_some());
    assert!(window.unread_of("second").is_some());
    second.works("inbox", json!({}));
    window.server.works("inbox", json!({}));
}

/// To ask at a prompt is what a hook does, and the node notes that hooks run where one asks. Here they still wake nobody.
#[test]
fn others_hear_the_same_of_a_window_that_gave_up_after_a_prompt() {
    let mut window = Window::new();
    let mut command = window.command();
    let _gave_up = Waiter::of(command.arg("--gave-up"));
    nothing_wakes(&mut window.api.0, "web");
    let before = window.api.0.works("who", json!({}));
    assert_eq!(window.unread(), None);
    assert_eq!(window.api.0.works("who", json!({})), before);
}
