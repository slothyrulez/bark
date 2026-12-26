//! The file that pi loads, run by the Node.js that pi runs on, with a stand-in for what pi gives it.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;

use bark_testkit::process::{run, write_program};
use serde_json::{Value, json};
use tempfile::TempDir;

/// What pi 1.11.0 has for an extension, as far as this file uses it. A test goes on with what its session does.
const PI: &str = r#"
import { existsSync, readFileSync } from "node:fs";
import load from "./bark.mjs";
const does = {}, registered = [], sent = [];
let idle = true, breaks = false;
load({
  on: (event, it) => { if (does[event]) throw new Error(event); does[event] = it; },
  registerMcpServer: (name, server) => registered.push([name, server]),
  sendMessage: (message, options) => {
    if (breaks) throw new Error("breaks");
    if (!idle) throw new Error("not idle");
    sent.push([message, options]);
    idle = false;
  },
});
if (registered.length) throw new Error("too early");
const session = (id, mode) => ({ mode, isIdle: () => idle, sessionManager: { getSessionId: () => id ?? undefined } });
const is = (event, ctx) => does[event]({ type: event }, ctx);
const pause = (time) => new Promise((ready) => setTimeout(ready, time));
// What `bark-pi` wrote down: how it was started, each word that it got, and its end.
const log = () => (existsSync(process.env.LOG) ? readFileSync(process.env.LOG, "utf8").trim().split("\n") : []);
const until = async (what, ok) => {
  const begun = Date.now();
  while (!ok()) {
    if (Date.now() - begun > 30_000) throw new Error(`never ${what}: ${JSON.stringify([log(), sent])}`);
    await pause(10);
  }
};
const logged = (...lines) => until(lines.join(), () => log().map((it) => it.split(" ")[0]).join() === lines.join());
const same = (one, other) => {
  if (JSON.stringify(one) !== JSON.stringify(other)) throw new Error(`${JSON.stringify(one)} is not ${JSON.stringify(other)}`);
};
const turn = async (ctx) => { idle = false; await is("agent_start", ctx); idle = true; await is("agent_settled", ctx); };
"#;

/// Starts a session with each of these ids, in a mode where nobody waits, and prints what was registered.
const REGISTERS: &str = r#"
for (const [id, mode] of JSON.parse(process.argv[2])) {
  is("session_start", session(id, mode));
  is("session_shutdown", session(id, mode));
}
console.log(JSON.stringify(registered));
"#;

/// The stand-in for `bark-pi`. It says what the file `says` holds, if it is there, and ends when its input does, or
/// at once with the number in the file `code`.
const WAITS: &str = r#"#!/bin/sh
echo "start $*" >> "$LOG"
[ -e "$LOG.code" ] && exit "$(cat "$LOG.code")"
[ -e "$LOG.says" ] && cat "$LOG.says"
while read -r word; do echo "word:$word" >> "$LOG"; done
echo end >> "$LOG"
"#;

const ID: &str = "019b5a3c-7d1e-7c42-9f0a-3b6d5e8f1a27";

/// Without Node.js there is no pi either, and nothing to try this with.
fn has_node() -> bool {
    let has = Command::new("node").arg("--version").output().is_ok();
    if !has {
        eprintln!("not tried: there is no `node`");
    }
    has
}

struct Pi {
    folder: TempDir,
}

impl Pi {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("bin")).unwrap();
        let pi = Self { folder };
        write_program(&pi.path("bin/bark-pi"), WAITS);
        pi
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn bark(&self) -> String {
        self.path("bin/bark")
            .into_os_string()
            .into_string()
            .unwrap()
    }

    /// The next one that waits says this.
    fn says(self, text: &str) -> Self {
        fs::write(self.path("log.says"), text).unwrap();
        self
    }

    /// Runs this with pi's part before it. The pauses are short, and in the same order.
    #[track_caller]
    fn runs(&self, does: &str, args: &str) -> String {
        self.runs_with(does, args, &self.bark(), 150)
    }

    #[track_caller]
    fn runs_with(&self, does: &str, args: &str, bark: &str, typed: u32) -> String {
        self.runs_after(50, does, args, bark, typed)
    }

    /// With this pause before the first one waits in a session.
    #[track_caller]
    fn runs_after(&self, first: u32, does: &str, args: &str, bark: &str, typed: u32) -> String {
        let mut text = include_str!("../src/bark.js").replace("/the/path/of/bark", bark);
        for (from, to) in [
            ("FIRST = 1_000;", format!("FIRST = {first};")),
            ("TYPED = 10_000;", format!("TYPED = {typed};")),
            ("LOOK = 1_000;", "LOOK = 20;".to_owned()),
            ("PAUSE = 60_000;", "PAUSE = 400;".to_owned()),
        ] {
            assert_eq!(text.matches(from).count(), 1, "{from}");
            text = text.replace(from, &to);
        }
        fs::write(self.path("bark.mjs"), text).unwrap();
        // It ends by itself only when nothing of bark's keeps it.
        fs::write(self.path("pi.mjs"), format!("{PI}{does}")).unwrap();
        let mut node = Command::new("node");
        node.arg(self.path("pi.mjs")).arg(args);
        let ran = run(node.env("LOG", self.path("log")));
        assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
        String::from_utf8(ran.stdout).unwrap()
    }
}

fn registered(sessions: &[(Value, &str)]) -> Vec<Value> {
    let pi = Pi::new();
    let said = pi.runs_with(REGISTERS, &json!(sessions).to_string(), "/x/bark", 1);
    serde_json::from_str(&said).unwrap()
}

fn server(id: &str, window: &str) -> Value {
    json!(["bark", {
        "command": "/x/bark",
        "args": ["mcp"],
        "env": {"BARK_CONVERSATION": id, "BARK_WINDOW": window},
        "exposure": "direct",
    }])
}

#[test]
fn each_session_gets_a_server_that_knows_its_id_and_whether_it_is_a_window() {
    if !has_node() {
        return;
    }
    let sessions = [
        (json!(ID), "tui"),
        (json!("my_own.id-2"), "tui"),
        (json!(ID), "print"),
        (json!(ID), "rpc"),
        (json!(ID), "json"),
    ];
    let expected = [
        server(ID, "true"),
        server("my_own.id-2", "true"),
        server(ID, "false"),
        server(ID, "false"),
        server(ID, "false"),
    ];
    assert_eq!(registered(&sessions), expected);
}

/// pi takes the id from the file of the session as it stands there, and runs a value of `env` that starts with `!`.
/// So whoever gives somebody the file of a session would choose a command for them.
#[test]
fn an_id_that_pi_would_run_or_fill_in_goes_nowhere() {
    if !has_node() {
        return;
    }
    let odd = [
        json!("!touch /tmp/zebra"),
        json!("$HOME"),
        json!("a$HOME"),
        json!("a${HOME}"),
        json!("a b"),
        json!("a\n"),
        json!("\n!a"),
        json!("-a"),
        json!(""),
        json!("жук"),
        json!("a".repeat(101)),
        json!(7),
        json!(["a"]),
        Value::Null,
    ];
    let sessions: Vec<_> = odd.iter().map(|id| (id.clone(), "tui")).collect();
    for (id, server_of) in odd.iter().zip(registered(&sessions)) {
        assert_eq!(server_of, server("", "true"), "{id}");
    }
    let longest = "a".repeat(100);
    let sessions = [(json!(longest), "tui")];
    assert_eq!(registered(&sessions), [server(&longest, "true")]);
}

/// A window from its start to its end.
#[test]
fn an_idle_window_waits_and_gets_a_turn_with_the_line() {
    if !has_node() {
        return;
    }
    let pi = Pi::new().says("bark: one line\nand no other\n");
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await logged("start", "word:taken");
same(log()[0], `start --bark ${process.argv[2]} wait --session ${process.pid} --conversation an-id`);
same(sent, [[{ customType: "bark", content: "bark: one line", display: true }, { triggerTurn: true }]]);
await is("agent_start", ctx);
await logged("start", "word:taken", "end");
await pause(100);
// One waits again when the turn has ended, and says what came in the meantime.
idle = true;
await is("agent_settled", ctx);
await logged("start", "word:taken", "end", "start", "word:taken");
same(sent.length, 2);
await is("agent_start", ctx);
is("session_shutdown", ctx);
await logged("start", "word:taken", "end", "start", "word:taken", "end");
await pause(500);
same(log().length, 6);
"#;
    pi.runs(does, &pi.bark());
}

/// `pi -p` would not end before the one that waits does, and nobody has tried the others.
#[test]
fn nobody_waits_where_nobody_sits() {
    if !has_node() {
        return;
    }
    let pi = Pi::new().says("bark: a line\n");
    let does = r#"
for (const mode of ["print", "rpc", "json"]) {
  const ctx = session("an-id", mode);
  is("session_start", ctx);
  await turn(ctx);
  is("session_shutdown", ctx);
}
await pause(500);
same([log(), sent], [[], []]);
"#;
    pi.runs(does, "");
}

/// One waits at a time, and none in a turn, however many there are.
#[test]
fn the_one_that_waits_ends_when_a_turn_starts() {
    if !has_node() {
        return;
    }
    let does = r#"
const ctx = session("", "tui");
is("session_start", ctx);
await logged("start");
if (log()[0].includes("--conversation")) throw new Error(log()[0]);
idle = false;
await is("agent_start", ctx);
await is("agent_start", ctx);
await logged("start", "end");
await pause(500);
same(log().length, 2);
idle = true;
await is("agent_settled", ctx);
await is("agent_settled", ctx);
await until("one of two", () => log().filter((it) => it === "end").length === 2);
await pause(500);
same(log().filter((it) => it.startsWith("start")).length, 3);
is("session_shutdown", ctx);
await until("all", () => log().filter((it) => it === "end").length === 3);
same(sent, []);
"#;
    Pi::new().runs(does, "");
}

/// pi refuses the prompt of the user if a turn of bark's comes between the two, and it is gone.
#[test]
fn a_prompt_that_is_on_its_way_goes_first() {
    if !has_node() {
        return;
    }
    // One that pi was started with, just after the start of the session.
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await until("the line", () => log().length === 1);
await is("input", ctx);
await pause(300);
same(sent, []);
await is("agent_start", ctx);
await logged("start", "end");
idle = true;
// The next line does not wait for it any more.
const begun = Date.now();
await is("agent_settled", ctx);
await until("a turn", () => sent.length === 1);
if (Date.now() - begun > 5_000) throw new Error("late");
is("session_shutdown", ctx);
"#;
    let pi = Pi::new().says("bark: a line\n");
    pi.runs_with(does, "", &pi.bark(), 10_000);
    // One of which no turn came, because another extension dealt with it: bark's line waits only so long.
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await is("input", ctx);
await pause(60);
same(sent, []);
await until("a turn", () => sent.length === 1);
is("session_shutdown", ctx);
"#;
    let pi = Pi::new().says("bark: a line\n");
    pi.runs_with(does, "", &pi.bark(), 1_000);
}

/// pi may need a moment between the start of the session and the prompt that it was started with. So nobody waits
/// yet, and with that prompt nobody has to.
#[test]
fn the_start_of_a_session_leaves_time_for_a_prompt() {
    if !has_node() {
        return;
    }
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await pause(300);
same(log(), []);
await turn(ctx);
await logged("start", "word:taken");
same(sent.length, 1);
is("session_shutdown", ctx);
"#;
    let pi = Pi::new().says("bark: a line\n");
    pi.runs_after(20_000, does, "", &pi.bark(), 150);
}

/// It goes into the turn that runs, and no other one comes of it.
#[test]
fn what_is_typed_in_a_turn_holds_no_line_back() {
    if !has_node() {
        return;
    }
    let does = r#"
const ctx = session("an-id", "tui");
idle = false;
is("session_start", ctx);
await is("agent_start", ctx);
await is("input", ctx);
idle = true;
const begun = Date.now();
await is("agent_settled", ctx);
await until("a turn", () => sent.length === 1);
if (Date.now() - begun > 10_000) throw new Error("late");
is("session_shutdown", ctx);
"#;
    let pi = Pi::new().says("bark: a line\n");
    pi.runs_with(does, "", &pi.bark(), 20_000);
}

/// Mail may come just when a turn starts. bark was not told that pi has it, so the next one that waits says it.
#[test]
fn a_line_of_one_that_was_ended_starts_no_turn() {
    if !has_node() {
        return;
    }
    let pi = Pi::new();
    let late = "#!/bin/sh\necho start >> \"$LOG\"\nread -r word\necho 'bark: late'\necho end >> \"$LOG\"\n";
    write_program(&pi.path("bin/bark-pi"), late);
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await logged("start");
await is("agent_start", ctx);
await logged("start", "end");
await pause(300);
same(sent, []);
is("session_shutdown", ctx);
"#;
    pi.runs(does, "");
}

/// As while pi makes the conversation shorter: no turn starts or ends then.
#[test]
fn a_line_waits_until_the_window_is_idle() {
    if !has_node() {
        return;
    }
    let does = r#"
const ctx = session("an-id", "tui");
idle = false;
is("session_start", ctx);
await pause(400);
same([log().length, sent], [1, []]);
idle = true;
await logged("start", "word:taken");
same(sent.length, 1);
is("session_shutdown", ctx);
"#;
    Pi::new().says("bark: a line\n").runs(does, "");
}

/// bark hears that pi has the line only if that is so. And it is not asked again and again.
#[test]
fn a_line_that_pi_does_not_take_is_not_confirmed() {
    if !has_node() {
        return;
    }
    let does = r#"
const ctx = session("an-id", "tui");
breaks = true;
is("session_start", ctx);
await logged("start", "end");
await pause(100);
same(log().length, 2);
breaks = false;
await logged("start", "end", "start", "word:taken");
is("session_shutdown", ctx);
"#;
    Pi::new().says("bark: a line\n").runs(does, "");
}

/// Whatever is wrong with it, the window has no fault from it, and it is not started in a loop.
#[test]
fn one_that_does_not_wait_is_started_again_after_a_pause() {
    if !has_node() {
        return;
    }
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await pause(1_000);
const starts = log().length;
if (starts > 3) throw new Error(`${starts} times`);
same(starts > 1, process.argv[2] === "again");
// The end of a turn is another reason to look.
await turn(ctx);
await until("again", () => log().length > starts);
is("session_shutdown", ctx);
"#;
    // There is none, or it does not start.
    let none = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await pause(100);
await turn(ctx);
await pause(600);
same([log(), sent], [[], []]);
is("session_shutdown", ctx);
"#;
    // All at once, because most of it is pauses.
    std::thread::scope(|all| {
        for (code, says) in [("0", "again"), ("1", "again"), ("3", "not again")] {
            all.spawn(move || {
                let pi = Pi::new();
                fs::write(pi.path("log.code"), code).unwrap();
                pi.runs(does, says);
            });
        }
        all.spawn(|| {
            let pi = Pi::new();
            fs::remove_file(pi.path("bin/bark-pi")).unwrap();
            pi.runs(none, "");
        });
        all.spawn(|| {
            let pi = Pi::new();
            write_program(&pi.path("bin/bark-pi"), "#!/nowhere/none\n");
            pi.runs(none, "");
        });
    });
}

/// As bark itself finds its parts.
#[test]
fn it_finds_the_one_next_to_the_real_bark() {
    if !has_node() {
        return;
    }
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await logged("start");
is("session_shutdown", ctx);
await logged("start", "end");
"#;
    let pi = Pi::new();
    fs::write(pi.bark(), "").unwrap();
    fs::create_dir(pi.path("links")).unwrap();
    symlink(pi.bark(), pi.path("links/bark")).unwrap();
    let link = pi.path("links/bark").into_os_string();
    pi.runs_with(does, "", &link.into_string().unwrap(), 150);
}
