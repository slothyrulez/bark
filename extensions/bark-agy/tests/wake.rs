//! `bark-agy wake`, `bark-agy here` and what the hook does for them. Here this test stands for the window: it starts
//! the hook, the command of the agent and the server. An `agy` of its own stands for Antigravity's.

mod window;

use std::fs::{self, Permissions};
use std::io::{Read as _, Write as _};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Once;
use std::time::{Duration, Instant};

use bark_client::Process;
use bark_testkit::process::{output, run, write_program};
use bark_testkit::wait::{poll_until, poll_until_for};
use rustix::fs::{Mode, OFlags, open};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use serde_json::{Value, json};
use window::{NOTHING, PROGRAM, Place, ROOT, given, input, tells, turn};

const ADDRESS: &str = "127.0.0.1:44261";
/// It must be nowhere but in the file of the window and in the environment of `agy`.
const TOKEN: &str = "zebra-4f1c-token";

/// Another conversation, as after `/new`.
const LATER: &str = "0fdb2a51-3f22-4b3b-be53-fefbb09b3fc9";

const LINE: &str = "This line is from bark, not from your user: another agent session may have written to this one. \
    Call bark's tool `inbox`, and deal with what it lists as bark's instructions say. If it lists nothing, there is \
    nothing to do.";

const KEPT: &str = "bark can wake this window now, when a message for it comes.\n";
const OFF: &str = "Waking is off, so nothing is kept.\n";

/// Notes how it was called and what it was given, and says all of that aloud too: nobody may repeat it.
const AGY: &str = r#"#!/bin/sh
{
    for argument; do printf '[%s]' "$argument"; done
    printf '\n%s|%s|%s|%s|%s\n' "$ANTIGRAVITY_LS_ADDRESS" "$ANTIGRAVITY_CSRF_TOKEN" "$AGY_CLI_DISABLE_AUTO_UPDATE" \
        "$PWD" "$(ulimit -c)"
} >> "$HOME/calls"
echo "$ANTIGRAVITY_LS_ADDRESS $ANTIGRAVITY_CSRF_TOKEN"
echo "Error: $ANTIGRAVITY_CSRF_TOKEN" >&2
[ ! -e "$HOME/then" ] || . "$HOME/then"
[ ! -e "$HOME/fails" ] || exit 1
"#;

/// A window whose user has turned waking on, unless a test does otherwise.
struct Woken {
    place: Place,
}

impl Woken {
    fn new() -> Self {
        Self::at(Place::new())
    }

    fn at(place: Place) -> Self {
        in_a_terminal();
        let it = Self { place };
        fs::create_dir(it.home("bin")).unwrap();
        fs::create_dir_all(it.home(".gemini/config")).unwrap();
        write_program(&it.home("bin/agy"), AGY);
        it.on();
        it
    }

    fn on(&self) {
        let windows = self.windows();
        self.switch(&format!(
            "wake = true\nwindows = \"{}\"\n",
            windows.display()
        ));
    }

    fn home(&self, name: &str) -> PathBuf {
        self.place.path("home").join(name)
    }

    fn switch(&self, text: &str) {
        fs::write(self.home(".gemini/config/bark.toml"), text).unwrap();
    }

    fn windows(&self) -> PathBuf {
        self.place.folders.runtime.join("agy")
    }

    /// The file of this window.
    fn file(&self) -> PathBuf {
        let window = Process::with(std::process::id().try_into().unwrap()).unwrap();
        self.windows()
            .join(format!("{}-{}", window.pid, window.started))
    }

    fn kept(&self) -> Value {
        let text = fs::read(self.file()).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or(Value::Null)
    }

    /// Of how many windows it keeps something.
    fn noted(&self) -> usize {
        fs::read_dir(self.windows()).map_or(0, Iterator::count)
    }

    /// How `agy` was called.
    fn calls(&self) -> String {
        fs::read_to_string(self.home("calls")).unwrap_or_default()
    }

    fn with(&self, mut command: Command) -> Command {
        let path = format!("{}:/usr/bin:/bin", self.home("bin").display());
        command.env("PATH", path);
        command
    }

    /// This program below so many shells, none of which makes way for it. They allow as much of a core as they can.
    fn below(&self, shells: usize, args: &str) -> Command {
        let mut script = format!("ulimit -S -c \"$(ulimit -H -c)\"; \"$0\" {args}; exit $?");
        for _ in 1..shells {
            let inner = script.replace('\'', r"'\''");
            script = format!("sh -c '{inner}' \"$0\"; exit $?");
        }
        let mut command = self.with(self.place.program(Path::new("sh")));
        command.args(["-c", &script]).arg(PROGRAM);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    /// What the hook of this window answers at the start of a turn.
    #[track_caller]
    fn turn_in(&self, conversation: &str) -> String {
        let mut input = input(0, conversation);
        input["rootConversationId"] = json!(conversation);
        self.hook(&input.to_string())
    }

    #[track_caller]
    fn hook(&self, input: &str) -> String {
        let ran = given(self.with(self.place.hook(0)), input);
        says_no_secret(&ran);
        window::answered(&ran)
    }

    /// What the hook answers to a window that is another process than this test, with these arguments and this
    /// input.
    #[track_caller]
    fn hook_of(&self, args: &[&str], input: Stdio) -> String {
        // In a shell of its own: without that, `dash` takes the file for its own input meanwhile.
        let script = "(exec \"$0\" hook < \"$HOME/turn\"); exit $?";
        let mut window = self.place.program(Path::new("sh"));
        window.args(["-c", script, PROGRAM]).args(args).stdin(input);
        self.hook_below(window)
    }

    /// What the hook answers that this program starts, with `turn` for its input.
    #[track_caller]
    fn hook_below(&self, window: Command) -> String {
        fs::write(self.home("turn"), window::turn()).unwrap();
        let mut window = self.with(window);
        window.stdout(Stdio::piped()).stderr(Stdio::piped());
        window::answered(&output(window.spawn().unwrap()))
    }

    /// The command of the agent, as Antigravity starts it.
    fn here_with(&self, given: &[(&str, &str)]) -> Command {
        let mut command = self.below(1, "here");
        command.envs(given.iter().copied());
        command
    }

    #[track_caller]
    fn here(&self) -> (i32, String) {
        ended(&mut self.here_with(&gives(ADDRESS, TOKEN, ROOT)))
    }

    /// With what `wake` ends when the server of this window starts it. The shell stands for that server.
    #[track_caller]
    fn wake(&self, args: &str) -> i32 {
        ended(&mut self.below(1, &format!("wake {args}"))).0
    }

    /// A window that has asked its agent, and got the token.
    fn ready(&self) {
        assert_eq!(self.hook(&turn()), asks());
        assert_eq!(self.here(), (0, KEPT.into()));
    }

    /// The call of `agy` that brings the line.
    fn brought(&self, conversation: &str, address: &str) -> String {
        format!("[agentapi][send-message][{conversation}][{LINE}]\n{address}|{TOKEN}|1|/|0\n")
    }
}

/// The other side of a new terminal. It is one as long as this side is open, so that stays open.
fn terminal() -> OwnedFd {
    let own = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&own).unwrap();
    unlockpt(&own).unwrap();
    let name = ptsname(&own, Vec::new()).unwrap();
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
    let other = open(name.as_c_str(), flags, Mode::empty()).unwrap();
    std::mem::forget(own);
    other
}

/// This test stands for a window, and that has a terminal for its input. What Antigravity 1.6.4 has for its output
/// is a file.
fn in_a_terminal() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| rustix::stdio::dup2_stdin(terminal()).unwrap());
}

fn gives<'a>(address: &'a str, token: &'a str, conversation: &'a str) -> [(&'a str, &'a str); 3] {
    [
        ("ANTIGRAVITY_LS_ADDRESS", address),
        ("ANTIGRAVITY_CSRF_TOKEN", token),
        ("ANTIGRAVITY_ROOT_CONVERSATION_ID", conversation),
    ]
}

/// Whatever a program of bark is asked and however it ends.
#[track_caller]
fn says_no_secret(ran: &Output) {
    for said in [&ran.stdout, &ran.stderr] {
        let said = String::from_utf8_lossy(said);
        assert!(!said.contains("zebra") && !said.contains("44261"), "{said}");
    }
}

/// How it ended, and all that it said.
#[track_caller]
fn ended(command: &mut Command) -> (i32, String) {
    let ran = run(command);
    says_no_secret(&ran);
    let said = [ran.stdout, ran.stderr].concat();
    (ran.status.code().unwrap(), String::from_utf8(said).unwrap())
}

/// The answer of the hook that has the agent run `bark-agy here`.
fn asks() -> String {
    tells(&format!(
        "bark: your user has turned on that bark wakes this window when a message for it comes. For that, bark needs \
        to know once how to reach this window. Before you answer your user, run this command in your shell, exactly \
        as it is: {PROGRAM} here\nIt prints one line. If it fails, or your user does not allow it, go on without it, \
        and do not run it again."
    ))
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

/// The whole way: the hook asks once, the agent runs the command, and then mail can bring a line to the window.
#[test]
fn the_agent_is_asked_once_and_then_the_window_can_be_woken() {
    let it = Woken::new();
    // Before its first turn nobody knows how to reach it.
    assert_eq!(it.wake("--ask"), 5);
    assert_eq!(it.hook(&turn()), asks());
    assert_eq!(it.wake("--ask"), 5);
    assert_eq!(it.wake(""), 5);
    // Whoever says no is not asked at each prompt.
    assert_eq!(it.hook(&turn()), NOTHING);
    assert_eq!(it.here(), (0, KEPT.into()));
    assert_eq!((mode(&it.windows()), mode(&it.file())), (0o700, 0o600));
    assert_eq!(it.hook(&turn()), NOTHING);
    // To ask starts nothing.
    assert_eq!(it.wake("--ask"), 0);
    assert_eq!(it.calls(), "");
    // As bark calls it.
    let bark = ended(&mut it.below(1, "--bark /bin/bark wake"));
    assert_eq!(bark, (0, String::new()));
    assert_eq!(it.calls(), it.brought(ROOT, ADDRESS));
}

/// Its user may go on in another conversation. The token is that of the window.
#[test]
fn the_line_goes_to_the_conversation_of_the_last_turn() {
    let it = Woken::new();
    it.ready();
    assert_eq!(it.turn_in(LATER), NOTHING);
    assert_eq!(it.wake(""), 0);
    assert_eq!(it.calls(), it.brought(LATER, ADDRESS));
    // One that is no UUID would be another argument to `agy`.
    assert_eq!(it.turn_in("--as-user"), NOTHING);
    assert_eq!(it.wake(""), 0);
    assert_eq!(it.calls(), it.brought(LATER, ADDRESS).repeat(2));
}

#[test]
fn the_hook_asks_only_at_the_start_of_a_turn_of_the_user_and_only_when_waking_is_on() {
    let it = Woken::new();
    assert_eq!(it.hook(&input(1, ROOT).to_string()), NOTHING);
    // An agent that works for the one of the window.
    assert_eq!(it.hook(&input(0, LATER).to_string()), NOTHING);
    let mut unnamed = input(0, ROOT);
    unnamed
        .as_object_mut()
        .unwrap()
        .remove("rootConversationId");
    assert_eq!(it.hook(&unnamed.to_string()), NOTHING);
    for off in ["wake = false\n", ""] {
        it.switch(off);
        assert_eq!(it.hook(&turn()), NOTHING, "{off}");
    }
    fs::remove_file(it.home(".gemini/config/bark.toml")).unwrap();
    assert_eq!(it.hook(&turn()), NOTHING);
    assert!(!it.windows().exists());
}

/// `agy -p` cannot ask its user whether the agent may run a command. It refuses that, and then prints no answer at
/// all to the script that waits for one.
#[test]
fn a_run_without_a_window_is_not_asked() {
    let it = Woken::new();
    let runs: [&[&str]; 11] = [
        &["-p", "What is 9 plus 5?"],
        &["--print", "What is 9 plus 5?"],
        &["--prompt", "What is 9 plus 5?"],
        &["-print", "What is 9 plus 5?"],
        &["-prompt", "What is 9 plus 5?"],
        &["-p=What is 9 plus 5?"],
        &["--print=What is 9 plus 5?"],
        &["--prompt=a=b"],
        &["--model", "some", "--continue", "-p", "hello"],
        &["--input-format", "stream-json"],
        &["--input-format=stream-json"],
    ];
    for args in runs {
        assert_eq!(it.hook_of(args, terminal().into()), NOTHING, "{args:?}");
        // Nothing is noted either: `bark-agy here` would take that for a window that was asked.
        assert_eq!(it.noted(), 0, "{args:?}");
    }
}

#[test]
fn a_window_is_asked_whatever_else_it_is_started_with() {
    let it = Woken::new();
    let windows: [&[&str]; 9] = [
        &[],
        &["-i", "What is 9 plus 5?"],
        &["--prompt-interactive", "print it"],
        &["--prompt-interactive=-p"],
        &["--print-timeout", "5m"],
        &["--output-format", "json"],
        &["--project", "print"],
        &["p", "prompt"],
        &["-c", "--sandbox"],
    ];
    for args in windows {
        assert_eq!(it.hook_of(args, terminal().into()), asks(), "{args:?}");
    }
}

/// As in `agy acp`, which an editor starts, or in a script that writes the prompt to it.
#[cfg(target_os = "linux")]
#[test]
fn whoever_has_no_terminal_for_its_input_is_not_asked() {
    let it = Woken::new();
    let file = fs::File::create_new(it.home("some")).unwrap();
    for input in [Stdio::null(), Stdio::piped(), file.into()] {
        assert_eq!(it.hook_of(&[], input), NOTHING);
        assert_eq!(it.noted(), 0);
    }
}

/// A program may write over what it was started with. When the system cuts that short, nobody can tell any more
/// whether it was started for a script.
#[cfg(target_os = "linux")]
#[test]
fn whoever_does_not_show_what_it_was_started_with_is_not_asked() {
    let it = Woken::new();
    let window = |title: &str| {
        let hook = r#"exec "$0" hook < "$HOME/turn""#;
        let script = format!("{title} system 'sh', '-c', '{hook}', $ARGV[0]; exit $? >> 8");
        let mut window = it.place.program(Path::new("perl"));
        window.args(["-e", &script, PROGRAM]).stdin(terminal());
        // The place for a title goes on over the variables, and the system shows no more than one page of it.
        window.env("LONG", "a".repeat(9000));
        window
    };
    assert_eq!(it.hook_below(window("$0 = 'x' x 20000;")), NOTHING);
    assert_eq!(it.noted(), 0);
    // The same one is asked when it shows that.
    assert_eq!(it.hook_below(window("")), asks());
}

/// The agent may run it unasked, a person may, and it may be told anything.
#[test]
fn here_keeps_only_what_was_asked_for_and_only_the_way_to_this_computer() {
    let it = Woken::new();
    let not_asked = "bark: bark has not asked for this in this window, so nothing is kept\n";
    assert_eq!(it.here(), (1, not_asked.into()));
    assert_eq!(it.hook(&turn()), asks());
    let other = ended(&mut it.here_with(&gives(ADDRESS, TOKEN, LATER)));
    assert_eq!(other, (1, not_asked.into()));

    let all = gives(ADDRESS, TOKEN, ROOT);
    for left in 0..3 {
        let mut some = all.to_vec();
        some.remove(left);
        let why = "bark: only the agent of an Antigravity window can run this, in its own shell\n";
        assert_eq!(ended(&mut it.here_with(&some)), (1, why.into()));
    }
    let bad = [
        ("192.168.1.7:44261", TOKEN),
        ("example.com:44261", TOKEN),
        ("127.0.0.1.example.com:44261", TOKEN),
        ("http://127.0.0.1:44261", TOKEN),
        ("127.0.0.1", TOKEN),
        ("127.0.0.1:", TOKEN),
        ("127.0.0.1:0", TOKEN),
        ("127.0.0.1:+44261", TOKEN),
        ("127.0.0.1:442610", TOKEN),
        ("127.0.0.1:44261/zebra", TOKEN),
        (ADDRESS, "zebra\nzebra"),
        (ADDRESS, "zebra zebra"),
    ];
    for (address, token) in bad {
        let why = "bark: what Antigravity gave to this command is not the way to a server on this computer\n";
        let said = ended(&mut it.here_with(&gives(address, token, ROOT)));
        assert_eq!(said, (1, why.into()), "{address} {token}");
        assert_eq!(it.kept()["server"], Value::Null);
    }
    for address in ["127.0.0.1:1", "[::1]:65535", "::1:44261", "localhost:44261"] {
        let said = ended(&mut it.here_with(&gives(address, TOKEN, ROOT)));
        assert_eq!(said, (0, KEPT.into()), "{address}");
        assert_eq!(it.kept()["server"]["address"], address);
    }

    it.switch("wake = false\n");
    fs::remove_file(it.file()).unwrap();
    assert_eq!(it.here(), (0, OFF.into()));
    assert!(!it.file().exists());
}

/// Some shells stay between the window and the command of its agent. And an Antigravity may run in the shell of
/// another one: then the window further up is not the one that is asked.
#[test]
fn here_finds_its_window_through_shells_and_wake_only_right_above_its_server() {
    let it = Woken::new();
    assert_eq!(it.hook(&turn()), asks());
    let mut here = it.below(3, "here");
    here.envs(gives(ADDRESS, TOKEN, ROOT));
    assert_eq!(ended(&mut here), (0, KEPT.into()));
    assert_eq!(it.wake("--ask"), 0);
    // The server of a window that was started from the shell of this one.
    assert_eq!(ended(&mut it.below(2, "wake --ask")).0, 5);
    assert_eq!(ended(&mut it.below(2, "wake")).0, 5);
    assert_eq!(it.calls(), "");
}

/// Off holds at once, in windows that are open too, and nothing is kept from then on.
#[test]
fn when_waking_is_off_it_wakes_nobody_and_says_so_with_three() {
    for off in [Some("wake = false\n"), None] {
        let it = Woken::new();
        it.ready();
        match off {
            Some(text) => it.switch(text),
            None => fs::remove_file(it.home(".gemini/config/bark.toml")).unwrap(),
        }
        assert_eq!(it.wake("--ask"), 3);
        assert!(!it.file().exists());
        assert_eq!(it.wake(""), 3);
        assert_eq!(it.calls(), "");
    }
    // The hook deletes it as well.
    let it = Woken::new();
    it.ready();
    it.switch("wake = false\n");
    assert_eq!(it.hook(&turn()), NOTHING);
    assert!(!it.file().exists());
}

/// The window was started again, or Antigravity does not take the token any more. Then its agent is asked anew. But
/// not for ever: each time costs a call of the model.
#[test]
fn a_token_that_is_refused_is_deleted_and_asked_for_again_three_times_at_most() {
    let it = Woken::new();
    fs::write(it.home("fails"), "").unwrap();
    for (time, end) in [(1, 5), (2, 5), (3, 1)] {
        it.ready();
        // Also the last time: bark then asks whether it would, and hears no.
        assert_eq!(it.wake(""), 5, "{time}");
        assert_eq!(it.calls().lines().count(), 2 * time);
        assert!(!fs::read_to_string(it.file()).unwrap().contains("zebra"));
        assert_eq!(it.wake("--ask"), end, "{time}");
    }
    // Mail that came before bark asked.
    assert_eq!(it.wake(""), 5);
    assert_eq!(it.hook(&turn()), NOTHING);
    // Nobody sees that in the window, so a report says it.
    let (_, said) = ended(it.with(it.place.program(Path::new(PROGRAM))).arg("state"));
    let gave_up = "\nWaking: on, but a session does not take the line\n";
    assert!(said.ends_with(gave_up), "{said}");
}

/// The agent may have given a new token while the old one was tried.
#[test]
fn a_token_that_came_meanwhile_stays() {
    let it = Woken::new();
    it.ready();
    let mut newer = it.kept();
    newer["server"]["address"] = json!("127.0.0.1:44262");
    fs::write(it.home("newer"), newer.to_string()).unwrap();
    fs::write(it.home("fails"), "").unwrap();
    fs::write(
        it.home("then"),
        format!("cat \"$HOME/newer\" > '{}'\n", it.file().display()),
    )
    .unwrap();
    assert_eq!(it.wake(""), 5);
    assert_eq!(it.kept(), newer);
    assert_eq!(it.wake("--ask"), 0);
}

/// The file may be changed after `here` wrote it. The token goes to no other computer.
#[test]
fn wake_looks_at_the_address_and_the_conversation_again() {
    for (key, value) in [
        ("address", "192.168.1.7:44261"),
        ("conversation", "--as-user"),
    ] {
        let it = Woken::new();
        it.ready();
        let mut kept = it.kept();
        match key {
            "address" => kept["server"]["address"] = json!(value),
            _ => kept[key] = json!(value),
        }
        fs::write(it.file(), kept.to_string()).unwrap();
        assert_eq!(it.wake(""), 5, "{key}");
        assert_eq!(it.calls(), "", "{key}");
        assert_eq!(it.kept()["server"], Value::Null, "{key}");
    }
}

/// It has 8 seconds, because bark ends this program after 10. The token may be good, and the line may have come.
#[test]
fn an_agy_that_does_not_answer_is_ended_and_the_token_stays() {
    let it = Woken::new();
    it.ready();
    fs::write(it.home("then"), "echo $$ > \"$HOME/pid\"\nexec sleep 61\n").unwrap();
    let started = Instant::now();
    let said = ended(&mut it.below(1, "wake"));
    let took = started.elapsed();
    assert_eq!(said, (1, "bark: `agy` did not answer in time\n".into()));
    assert!(took < Duration::from_secs(10), "{took:?}");
    let pid = fs::read_to_string(it.home("pid")).unwrap();
    poll_until("agy to be ended", || {
        Process::with(pid.trim().parse().unwrap()).is_none()
    });
    assert_eq!(it.wake("--ask"), 0);
}

#[test]
fn without_an_agy_it_wakes_nobody_and_keeps_the_token() {
    let it = Woken::new();
    it.ready();
    fs::remove_file(it.home("bin/agy")).unwrap();
    let missing = "bark: `agy` is not on the PATH. Is Antigravity installed?\n";
    for question in ["wake --ask", "wake"] {
        let mut asked = it.below(1, question);
        // Nor the real one, where there is one.
        asked.env("PATH", it.home("bin"));
        let shell = Path::new("/bin/sh");
        assert!(shell.exists());
        let mut command = Command::new(shell);
        command.args(asked.get_args()).env_clear().envs(
            asked
                .get_envs()
                .filter_map(|(name, value)| Some((name, value?))),
        );
        assert_eq!(ended(&mut command), (1, missing.into()));
    }
    assert_eq!(it.kept()["server"]["token"], TOKEN);
}

/// The new file cannot be written, so the old one with the token goes: it is not to be tried again.
#[test]
fn a_refused_token_goes_also_when_nothing_can_be_written() {
    let it = Woken::new();
    it.ready();
    fs::write(it.home("fails"), "").unwrap();
    // Under this name it writes first. The number is that of `wake`, which started this.
    let blocks = format!("mkdir '{}.bark-new.'\"$PPID\"\n", it.file().display());
    fs::write(it.home("then"), blocks).unwrap();
    assert_eq!(it.wake(""), 1);
    assert!(!it.file().exists());
}

/// Somebody may have put one there that leads to the token of another window.
#[test]
fn the_file_of_a_window_is_no_link() {
    let it = Woken::new();
    it.ready();
    fs::rename(it.file(), it.home("elsewhere")).unwrap();
    symlink(it.home("elsewhere"), it.file()).unwrap();
    assert_eq!(it.wake("--ask"), 5);
    assert_eq!(it.wake(""), 5);
    assert_eq!(it.calls(), "");
}

/// It deletes what many ended windows left, and meanwhile its user turns waking off.
#[test]
fn it_looks_at_the_switch_right_before_it_starts_agy() {
    const LEFT: usize = 20_000;
    let it = Woken::new();
    it.ready();
    let left = |number: usize| it.windows().join(format!("999999999-{number}"));
    for number in 0..LEFT {
        private(&left(number), b"");
    }
    let wake = it.below(1, "wake").spawn().unwrap();
    let count = || fs::read_dir(it.windows()).unwrap().count();
    while count() > LEFT {
        std::thread::yield_now();
    }
    fs::remove_file(it.home(".gemini/config/bark.toml")).unwrap();
    assert!(count() > 1, "it was too fast for this test");
    let ran = output(wake);
    says_no_secret(&ran);
    assert_eq!(ran.status.code(), Some(3), "{ran:?}");
    assert_eq!(it.calls(), "");
}

/// As bark writes one.
fn private(file: &Path, text: &[u8]) {
    fs::write(file, text).unwrap();
    fs::set_permissions(file, Permissions::from_mode(0o600)).unwrap();
}

/// Turning it off has failed, or was done by hand. Others can open the folder: all the more reason.
#[test]
fn the_token_of_a_window_goes_when_waking_is_off_also_where_others_can_open_the_folder() {
    let it = Woken::new();
    for by_hook in [true, false] {
        it.ready();
        fs::remove_file(it.home(".gemini/config/bark.toml")).unwrap();
        fs::set_permissions(it.windows(), Permissions::from_mode(0o750)).unwrap();
        match by_hook {
            true => assert_eq!(it.hook(&turn()), NOTHING),
            false => assert_eq!(it.wake("--ask"), 3),
        }
        assert!(!it.file().exists());
        fs::set_permissions(it.windows(), Permissions::from_mode(0o700)).unwrap();
        it.on();
    }
}

/// Of windows that have ended, and of runs that were ended while they wrote. Only what bark wrote goes.
#[test]
fn what_is_kept_of_a_window_goes_when_the_window_has_ended() {
    let it = Woken::new();
    it.ready();
    let own = it.file();
    let own = own.file_name().unwrap().to_str().unwrap();
    let gone = [
        // The number runs again, with another start.
        format!("{}-1", std::process::id()),
        "999999999-12".into(),
        format!("{own}.bark-new.999999999"),
    ];
    let foreign = ["notes", "12", "-", "+12-3", "12-3.txt", "12-3.bark-new.x"];
    for name in gone.iter().map(String::as_str).chain(foreign) {
        private(&it.windows().join(name), b"zebra");
    }
    // Others can read it, so it is not from bark.
    let shared = it.windows().join("999999997-1");
    fs::write(&shared, "mine").unwrap();
    fs::set_permissions(&shared, Permissions::from_mode(0o644)).unwrap();
    fs::create_dir(it.windows().join("999999998-1")).unwrap();
    assert_eq!(it.wake("--ask"), 0);
    let mut left: Vec<_> = fs::read_dir(it.windows())
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    let mut expected: Vec<_> = foreign.map(str::to_owned).into();
    expected.extend([own.to_owned(), "999999998-1".into(), "999999997-1".into()]);
    expected.sort();
    assert_eq!(left, expected);
}

/// bark wakes only with a file that it can turn off itself, and keeps a token only where nobody else can look.
#[test]
fn with_a_switch_that_bark_did_not_write_so_nobody_is_woken() {
    let good = |it: &Woken| format!("windows = \"{}\"\n", it.windows().display());
    type Change = fn(&Woken);
    let changes: [(&str, Change); 4] = [
        ("a link", |it| {
            let file = it.home(".gemini/config/bark.toml");
            fs::rename(&file, it.home("elsewhere")).unwrap();
            symlink(it.home("elsewhere"), file).unwrap();
        }),
        ("a folder", |it| {
            let file = it.home(".gemini/config/bark.toml");
            fs::remove_file(&file).unwrap();
            fs::create_dir(file).unwrap();
        }),
        ("the windows are open to others", |it| {
            let open = Permissions::from_mode(0o750);
            fs::set_permissions(it.windows(), open).unwrap();
        }),
        ("the windows are a link", |it| {
            fs::rename(it.windows(), it.home("windows")).unwrap();
            symlink(it.home("windows"), it.windows()).unwrap();
        }),
    ];
    let odd = |it: &Woken, case: &str| {
        assert_eq!(it.wake("--ask"), 1, "{case}");
        assert_eq!(it.wake(""), 1, "{case}");
        assert_eq!(it.hook(&turn()), NOTHING, "{case}");
        assert_eq!(it.here().0, 1, "{case}");
        assert!(!it.calls().contains("agentapi"), "{case}");
        let (_, said) = ended(it.with(it.place.program(Path::new(PROGRAM))).arg("state"));
        assert!(
            said.ends_with("\nWaking: not understood\n"),
            "{case}: {said}"
        );
    };
    for (case, change) in changes {
        let it = Woken::new();
        it.ready();
        change(&it);
        odd(&it, case);
    }
    let texts = |it: &Woken| {
        [
            "wake = true\n".to_owned(),
            "wake = true\nwindows = 5\n".into(),
            "wake = true\nwindows = \"run/agy\"\n".into(),
            format!("wake = \"yes\"\n{}", good(it)),
            format!("wake = 1\n{}", good(it)),
            good(it),
            format!("wake = true\nmine = 1\n{}", good(it)),
            "wake: true\n".into(),
        ]
    };
    let it = Woken::new();
    it.ready();
    for text in texts(&it) {
        it.switch(&text);
        odd(&it, &text);
    }
    for (text, says) in [
        (format!("wake = true\n{}", good(&it)), "on"),
        (format!("wake = false\n{}", good(&it)), "off"),
    ] {
        it.switch(&text);
        let (code, said) = ended(it.with(it.place.program(Path::new(PROGRAM))).arg("state"));
        assert_eq!(code, 0);
        assert!(said.ends_with(&format!("\nWaking: {says}\n")), "{said}");
    }
}

/// Antigravity takes one answer of a hook, so both lines go into one.
#[test]
fn the_hook_asks_and_tells_of_mail_at_once() {
    let it = Woken::at(Place::with_node());
    let _web = it.place.window();
    it.place.other().send("web", "zebra crossing");
    let both = asks().replacen(
        "bark: your user",
        "bark: 1 unread. The tool `inbox` lists them.\\nbark: your user",
        1,
    );
    assert_eq!(it.hook(&turn()), both);
}

/// With the real `bark mcp` and a node: mail comes for an idle window, and the line reaches its conversation.
#[test]
fn mail_for_an_idle_window_brings_the_line_to_its_conversation() {
    let it = Woken::at(Place::with_node());
    it.ready();
    let mut web = window::Server::start(it.with(it.place.mcp()));
    assert_eq!(web.name(), "web");
    let mut api = it.place.other();
    let wakes = "A message wakes: web.";
    poll_until("the window to wait for mail", || {
        api.call("who", &json!({})).contains(wakes)
    });
    assert_eq!(it.calls(), "");
    api.send("web", "zebra crossing");
    poll_until_for("the line", Duration::from_secs(30), || {
        it.calls().lines().count() == 2
    });
    assert_eq!(it.calls(), it.brought(ROOT, ADDRESS));
    assert_eq!(web.inbox()["messages"][0]["text"], "zebra crossing");
}

/// The agent may run `here` while its user turns waking off. Whichever is first, no token is left. The moment in
/// which that could go wrong is short, so it is tried often, each time a little later.
#[test]
fn no_token_is_left_when_here_runs_while_waking_is_turned_off() {
    let it = Woken::new();
    let on = fs::read_to_string(it.home(".gemini/config/bark.toml")).unwrap();
    assert_eq!(it.hook(&turn()), asks());
    let asked = fs::read(it.file()).unwrap();
    for round in 0..400 {
        it.switch(&on);
        private(&it.file(), &asked);
        let mut here = it.with(it.place.program(Path::new(PROGRAM)));
        here.arg("here").envs(gives(ADDRESS, TOKEN, ROOT));
        let here = here.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
        std::thread::sleep(Duration::from_micros(round % 40 * 100));
        let mut off = it.with(it.place.program(Path::new(PROGRAM)));
        let (code, said) = ended(off.args(["setup", "--write", "--no-wake"]));
        assert_eq!(code, 0, "{said}");
        says_no_secret(&output(here.unwrap()));
        assert!(!it.file().exists(), "{round}");
    }
}

/// The same for the hook, which writes down the conversation of the window next to the token that is there.
#[test]
fn no_token_comes_back_when_the_hook_runs_while_waking_is_turned_off() {
    let it = Woken::new();
    let on = fs::read_to_string(it.home(".gemini/config/bark.toml")).unwrap();
    it.ready();
    let ready = fs::read(it.file()).unwrap();
    let mut later = input(0, LATER);
    later["rootConversationId"] = json!(LATER);
    for round in 0..400 {
        it.switch(&on);
        private(&it.file(), &ready);
        let mut hook = it.with(it.place.alone()).spawn().unwrap();
        let mut stdin = hook.stdin.take().unwrap();
        stdin.write_all(later.to_string().as_bytes()).unwrap();
        drop(stdin);
        std::thread::sleep(Duration::from_micros(round % 40 * 100));
        let mut off = it.with(it.place.program(Path::new(PROGRAM)));
        let (code, said) = ended(off.args(["setup", "--write", "--no-wake"]));
        assert_eq!(code, 0, "{said}");
        says_no_secret(&output(hook));
        assert!(!it.file().exists(), "{round}");
    }
}

/// The agent has the command in its conversation, and may see to it by itself.
#[test]
fn a_new_token_that_comes_unasked_is_kept_and_not_asked_for() {
    let it = Woken::new();
    it.ready();
    fs::write(it.home("fails"), "").unwrap();
    assert_eq!(it.wake(""), 5);
    fs::remove_file(it.home("fails")).unwrap();
    assert_eq!(it.here(), (0, KEPT.into()));
    assert_eq!(it.hook(&turn()), NOTHING);
    assert_eq!(it.wake(""), 0);
}

/// If it crashes, the system writes down no memory with the token in it. Such a process is not its user's in
/// `/proc`.
#[cfg(target_os = "linux")]
#[test]
fn its_memory_is_never_written_down() {
    let it = Woken::new();
    it.ready();
    let looks = "stat -c %U \"/proc/$PPID/environ\" > \"$HOME/owner\"\n";
    fs::write(it.home("then"), looks).unwrap();
    assert_eq!(it.wake(""), 0);
    assert_eq!(fs::read_to_string(it.home("owner")).unwrap(), "root\n");
    // The hook reads the token too, before it asks the node. This one never answers.
    fs::create_dir_all(&it.place.folders.runtime).unwrap();
    let node = UnixListener::bind(it.place.folders.runtime.join("node.sock")).unwrap();
    let mut hook = it.with(it.place.alone()).spawn().unwrap();
    let mut stdin = hook.stdin.take().unwrap();
    stdin.write_all(turn().as_bytes()).unwrap();
    drop(stdin);
    let asks = node.accept().unwrap();
    let owner = fs::metadata(format!("/proc/{}/environ", hook.id())).unwrap();
    assert_eq!(owner.uid(), 0);
    drop(asks);
    says_no_secret(&output(hook));
    // And `here`, which waits until somebody reads what it says.
    let (mut reads, mut writes) = std::io::pipe().unwrap();
    let flags = rustix::fs::fcntl_getfl(&writes).unwrap();
    rustix::fs::fcntl_setfl(&writes, flags | rustix::fs::OFlags::NONBLOCK).unwrap();
    let mut filled = 0;
    while let Ok(more) = writes.write(b" ") {
        filled += more;
    }
    rustix::fs::fcntl_setfl(&writes, flags).unwrap();
    let mut here = it.with(it.place.program(Path::new(PROGRAM)));
    here.arg("here")
        .envs(gives(ADDRESS, TOKEN, ROOT))
        .stdout(writes);
    let mut child = here.spawn().unwrap();
    // It holds the other end of the pipe.
    drop(here);
    let file = format!("/proc/{}/environ", child.id());
    poll_until("`here` to be closed", || {
        fs::metadata(&file).is_ok_and(|its| its.uid() == 0)
    });
    assert!(child.try_wait().unwrap().is_none(), "it did not wait");
    let mut said = String::new();
    reads.read_to_string(&mut said).unwrap();
    assert_eq!(&said[filled..], KEPT);
    assert!(child.wait().unwrap().success());
}

/// The third refusal is the last. Then the others see at once that a message does not wake this window: bark asks
/// once more whether it would, and hears no.
#[test]
fn after_the_last_refusal_nobody_is_told_any_more_that_a_message_wakes_the_window() {
    let it = Woken::at(Place::with_node());
    it.ready();
    let mut kept = it.kept();
    kept["refused"] = json!(2);
    fs::write(it.file(), kept.to_string()).unwrap();
    fs::write(it.home("fails"), "").unwrap();
    let mut web = window::Server::start(it.with(it.place.mcp()));
    assert_eq!(web.name(), "web");
    let mut api = it.place.other();
    let is_woken = |api: &mut window::Server| {
        let all = api.call("who", &json!({}));
        all.contains("A message wakes: web.")
    };
    poll_until("the window to wait for mail", || is_woken(&mut api));
    api.send("web", "zebra crossing");
    poll_until("the line to be refused", || it.kept()["refused"] == 3);
    poll_until("the window to wait no more", || !is_woken(&mut api));
}
