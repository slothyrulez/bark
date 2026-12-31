//! The file that pi loads, run by the Node.js that pi runs on, with a stand-in for what pi gives it.

use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::PathBuf;
use std::process::Command;

use bark_testkit::process::{run, write_program};
use serde_json::{Value, json};
use tempfile::TempDir;

/// What pi 1.11.0 has for an extension, as far as this file uses it. A test goes on with what its session does.
const PI: &str = r#"
import { existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import load from "./bark.mjs";
const does = {}, registered = [], sent = [];
let tools = [], active = [];
let idle = true, breaks = false, isOver = false;
// What the model gets, in this order.
const told = [];
load({
  on: (event, it) => { if (does[event]) throw new Error(event); does[event] = it; },
  getAllTools: () => tools,
  getActiveTools: () => active,
  registerMcpServer: (name, server) => registered.push([name, server]),
  sendMessage: (message, options) => {
    if (breaks || isOver) throw new Error("breaks");
    // pi keeps it, and gives it to the model with the next request that it makes anyway. It takes any `content`, and ends
    // when it shows one that is no text.
    if (options?.triggerTurn === false) return void told.push(typeof message.content === "string" ? message : "pi ends");
    if (!idle) throw new Error("not idle");
    sent.push([message, options]);
    idle = false;
  },
});
if (registered.length) throw new Error("too early");
// Who looks at the keys. pi gives them each one before it does anything with it itself.
const looks = new Set();
const onTerminalInput = (it) => { looks.add(it); return () => looks.delete(it); };
const session = (id, mode) =>
  ({ mode, ui: { onTerminalInput }, isIdle: () => idle, sessionManager: { getSessionId: () => id ?? undefined } });
const press = (key) => looks.forEach((it) => same(it(key) ?? "as it was", "as it was"));
const is = (event, ctx) => {
  isOver = event === "session_shutdown";
  return does[event]({ type: event }, ctx);
};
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
// A turn begins with this. pi waits for its extensions, however long they take, and is busy from then on.
const startsTurn = async (messageType, prompt) => {
  idle = false;
  const systemPromptOptions = { sections: {} };
  await does.before_agent_start({ type: "before_agent_start", messageType, prompt, systemPromptOptions }, session("an-id", "tui"));
  if (!("bark" in systemPromptOptions.sections)) throw new Error("no section");
  told.push(prompt);
};
const prompts = async (prompt) => { await startsTurn("user", prompt); idle = true; };
const line = (content) => ({ customType: "bark", content, display: true });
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

/// The stand-in for `bark-pi unread`. It says what the file `unread` holds, and does before that what `asked` says.
const ASKED: &str = r#"#!/bin/sh
case "$*" in *" unread "*)
  echo "$*" >> "$LOG.asks"
  . "$LOG.asked"
  cat "$LOG.unread"
  echo "$*" >> "$LOG.answers"
  exit ;;
esac
"#;

/// Does nothing until the file `go` is there. It ends too when the test is over.
const LATE: &str = r#"until [ -e "$LOG.go" ]; do [ -e "$0" ] || exit; sleep 0.01; done"#;

/// The stand-in for `bark-pi`. It complains, which nobody may see. It says what the file `says` holds, if it is there, and ends when its input does, or
/// at once with the number in the file `code`.
const WAITS: &str = r#"#!/bin/sh
echo "start $*" >> "$LOG"
echo "bark: a complaint" >&2
[ -e "$LOG.code" ] && exit "$(cat "$LOG.code")"
[ -e "$LOG.says" ] && cat "$LOG.says"
while read -r word; do echo "word:$word" >> "$LOG"; done
echo end >> "$LOG"
"#;

/// The same, but it says its line only when the test puts that there. It ends too when the test is over, as one that
/// failed does not say so.
const WAITS_FOR_LINE: &str = r#"#!/bin/sh
echo "start $*" >> "$LOG"
until [ -e "$LOG.says" ]; do [ -e "$0" ] || exit; sleep 0.01; done
cat "$LOG.says"
echo said >> "$LOG"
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
    /// How long a prompt waits for bark, in milliseconds. Long, unless a test is about that: this computer may be busy.
    limit: u32,
}

impl Pi {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("bin")).unwrap();
        let limit = 20_000;
        let pi = Self { folder, limit };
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

    /// With this in the place of `bark-pi`.
    fn with(program: &str) -> Self {
        let pi = Self::new();
        write_program(&pi.path("bin/bark-pi"), program);
        pi
    }

    /// With this as `bark-pi unread`, which does this before it answers.
    fn asked(does: &str, says: &str) -> Self {
        let pi = Self::with(ASKED);
        fs::write(pi.path("log.asked"), does).unwrap();
        fs::write(pi.path("log.unread"), says).unwrap();
        pi
    }

    /// A prompt waits so many milliseconds for bark.
    fn within(self, limit: u32) -> Self {
        Self { limit, ..self }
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
            ("LIMIT = 1_000;", format!("LIMIT = {};", self.limit)),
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
// Whatever pi still says of a session that is over.
await is("agent_settled", ctx);
await pause(500);
same([log().length, looks.size], [6, 0]);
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
await logged("start");
await is("input", ctx);
writeFileSync(`${process.env.LOG}.says`, "bark: a line\n");
await logged("start", "said");
await pause(300);
same(sent, []);
await is("agent_start", ctx);
await logged("start", "said", "end");
idle = true;
// The next line does not wait for it any more.
const begun = Date.now();
await is("agent_settled", ctx);
await until("a turn", () => sent.length === 1);
if (Date.now() - begun > 5_000) throw new Error("late");
is("session_shutdown", ctx);
"#;
    let pi = Pi::with(WAITS_FOR_LINE);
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

/// Another extension may take its time over a prompt, or ask the user something first, before bark hears of it. So an
/// Enter counts too.
#[test]
fn an_enter_holds_the_line_back() {
    if !has_node() {
        return;
    }
    // As terminals send it: also with the lock of the numbers on, the one next to those, when it is let go, and with Alt.
    let does = r#"
const ctx = session("an-id", "tui");
const says = `${process.env.LOG}.says`;
is("session_start", ctx);
let turns = 0, expected = 0;
const mail = async (does) => {
  await until("one that waits", () => log().filter((it) => it.startsWith("start")).length === turns + 1);
  await does();
  writeFileSync(says, "bark: a line\n");
  await until("the line", () => log().filter((it) => it === "said").length === turns + 1);
};
const next = async () => {
  turns += 1;
  idle = false;
  await is("agent_start", ctx);
  await until("the end", () => log().filter((it) => it === "end").length === turns);
  rmSync(says);
  press("\r");
  idle = true;
  await is("agent_settled", ctx);
};
for (const enter of ["\r", "\n", "\x1b[13u", "\x1b[13;129u", "\x1b[57414u", "\x1b[13;1:3u", "\x1bOM", "\x1b\r", "\x1b[27;3;13~"]) {
  await mail(() => press(enter));
  await pause(200);
  same([enter, sent.length], [enter, expected]);
  await next();
}
// Nothing else does, and an Enter in a turn does not either.
for (const key of ["", "a", "13u", "\x1b", "\x1b[A", "\x1b[113u", "\x1bOA", "\x1b[27;3;113~", "\x1b[200~a\rb\x1b[201~", undefined]) {
  const begun = Date.now();
  await mail(() => key === undefined || press(key));
  expected += 1;
  await until(`a turn after ${JSON.stringify(key)}`, () => sent.length === expected);
  if (Date.now() - begun > 10_000) throw new Error("late");
  await next();
}
await until("the last one", () => log().filter((it) => it.startsWith("start")).length === turns + 1);
writeFileSync(says, "");
is("session_shutdown", ctx);
press("\r");
"#;
    let pi = Pi::with(WAITS_FOR_LINE);
    pi.runs_with(does, "", &pi.bark(), 20_000);
    // A pi that shows nobody its keys.
    let does = r#"
for (const ui of [undefined, {}]) {
  const ctx = { ...session("an-id", "tui"), ui };
  const before = sent.length;
  is("session_start", ctx);
  await until("a turn", () => sent.length === before + 1);
  is("session_shutdown", ctx);
  idle = true;
}
"#;
    Pi::new().says("bark: a line\n").runs(does, "");
}

/// Waking may be turned off, or another one may take its place, while the window is busy.
#[test]
fn a_line_that_is_held_goes_with_the_one_that_said_it() {
    if !has_node() {
        return;
    }
    let ends = |code: u8| {
        format!(
            r#"#!/bin/sh
echo start >> "$LOG"
echo 'bark: a line'
echo said >> "$LOG"
until [ -e "$LOG.off" ]; do [ -e "$0" ] || exit; sleep 0.01; done
echo end >> "$LOG"
exit {code}
"#
        )
    };
    let does = r#"
const ctx = session("an-id", "tui");
idle = false;
is("session_start", ctx);
await logged("start", "said");
await pause(100);
writeFileSync(`${process.env.LOG}.off`, "");
await logged("start", "said", "end");
await pause(100);
idle = true;
await pause(200);
same([log().length, sent], [3, []]);
is("session_shutdown", ctx);
"#;
    for code in [0, 3] {
        Pi::with(&ends(code)).runs(does, "");
    }
}

/// Then pi has the line, and nothing in the window tells that bark did not hear so.
#[test]
fn one_that_does_not_hear_the_word_is_no_fault_in_the_window() {
    if !has_node() {
        return;
    }
    let deaf = r#"#!/bin/sh
echo start >> "$LOG"
exec 0<&-
echo 'bark: a line'
until [ -e "$LOG.off" ]; do [ -e "$0" ] || exit; sleep 0.01; done
echo end >> "$LOG"
"#;
    let does = r#"
const ctx = session("an-id", "tui");
is("session_start", ctx);
await until("a turn", () => sent.length === 1);
await pause(100);
writeFileSync(`${process.env.LOG}.off`, "");
await logged("start", "end");
is("session_shutdown", ctx);
"#;
    Pi::with(deaf).runs(does, "");
}

/// pi shows the model a server's tools, but not what the server says about them.
#[test]
fn the_prompt_has_what_the_server_says_about_its_tools() {
    if !has_node() {
        return;
    }
    let does = r#"
const begins = () => {
  const systemPromptOptions = { sections: { other: "stays" } };
  same(does.before_agent_start({ systemPromptOptions }, session("an-id", "tui")) ?? "nothing", "nothing");
  return systemPromptOptions;
};
// As pi reads it, which is after the last extension had its say.
const written = (its) => ({ ...its.sections });
const of = (server, instructions) => ({ name: `mcp__${server}__inbox`, namespace: { name: `mcp__${server}`, instructions } });
// The server is there only after bark's file was asked, as before the first turn.
const its = begins();
same(written(its), { other: "stays" });
tools = [{ name: "read" }, of("docs", "Of docs."), of("bark", "The rule.")];
active = ["read", "mcp__docs__inbox"];
same(written(its), { other: "stays" });
active.push("mcp__bark__inbox");
same(written(its), { other: "stays", bark: "The rule." });
// Again, or from a second copy of the file: still one.
does.before_agent_start({ systemPromptOptions: its });
same(written(its), { other: "stays", bark: "The rule." });
tools = [of("bark")];
same(written(begins()), { other: "stays" });
// Whatever is wrong with pi, the turn goes on.
tools = undefined;
same(written(begins()), { other: "stays" });
"#;
    Pi::new().runs(does, "");
}

#[test]
fn what_bark_has_to_say_stands_before_the_prompt_and_starts_no_turn() {
    if !has_node() {
        return;
    }
    let does = r#"
await prompts("one");
// Another session in this process has a mailbox of its own.
is("session_start", session("an-id", "print"));
await prompts("two");
same(told, [line("bark: 1 unread"), "one", line("bark: 1 unread"), "two"]);
same(sent, []);
const asks = readFileSync(`${process.env.LOG}.asks`, "utf8").trim().split("\n");
const ask = `--bark ${process.argv[2]} unread --session ${process.pid}`;
same(asks, [ask, `${ask} --conversation an-id`]);
"#;
    let pi = Pi::asked("", r#"{"text":"bark: 1 unread","later":7}"#);
    pi.runs(does, &pi.bark());
}

/// Such as bark's own line for mail that has just come.
#[test]
fn a_turn_that_no_prompt_starts_hears_nothing() {
    if !has_node() {
        return;
    }
    let does = r#"
await startsTurn("custom");
await startsTurn(undefined);
same([told.length, existsSync(`${process.env.LOG}.asks`)], [2, false]);
"#;
    Pi::asked("", r#"{"text":"bark: 1 unread"}"#).runs(does, "");
}

/// pi waits for bark without a limit of its own, shows its user every error, and ends when it has to show a message that is no text.
#[test]
fn a_prompt_goes_whatever_bark_does() {
    if !has_node() {
        return;
    }
    let good = r#"{"text":"bark: 1 unread","once":"bark: you are web now"}"#;
    let prompt = "await prompts(\"go on\"); same(told, [\"go on\"]);";
    for says in [
        "",
        "\n\n",
        "bark: 1 unread",
        "{",
        "null",
        "7",
        "[]",
        "{}",
        r#"{"text":7,"once":7}"#,
        r#"{"text":""}"#,
        r#"{"text":["bark"]}"#,
        r#"{"once":"bark: you are web now"}"#,
    ] {
        eprintln!("{says:?}");
        Pi::asked("", says).runs(prompt, "");
    }
    for does in ["trap 'exit 1' EXIT", "kill -9 $$"] {
        eprintln!("{does}");
        Pi::asked(does, good).runs(prompt, "");
    }
    // It never answers.
    Pi::asked(LATE, good).within(150).runs(prompt, "");
    let gone = Pi::asked("", good);
    fs::remove_file(gone.path("bin/bark-pi")).unwrap();
    gone.runs(prompt, "");
    // Such as one that is not whole yet, while bark is updated.
    let no_program = Pi::asked("", good);
    fs::set_permissions(
        no_program.path("bin/bark-pi"),
        Permissions::from_mode(0o644),
    )
    .unwrap();
    no_program.runs(prompt, "");
    Pi::asked("", good).runs(&format!("breaks = true; {prompt}"), "");
}

/// The process of bark says a new name only once. Counts are asked anew at the next prompt: the agent may have dealt with that mail.
#[test]
fn of_an_answer_that_comes_too_late_only_what_is_said_once_is_given() {
    if !has_node() {
        return;
    }
    let does = r#"
const LOG = process.env.LOG;
await prompts("one");
same(told, ["one"]);
idle = false;
writeFileSync(`${LOG}.go`, "");
await until("the answer", () => existsSync(`${LOG}.answers`));
const { once } = JSON.parse(readFileSync(`${LOG}.unread`, "utf8"));
const isSaid = typeof once === "string";
if (isSaid) await until("the name", () => told.length === 2);
await pause(200);
same(told, isSaid ? ["one", line(once)] : ["one"]);
same(sent, []);
"#;
    for says in [
        r#"{"text":"bark: you are web now. 3 unread","once":"bark: you are web now"}"#,
        r#"{"text":"bark: 3 unread"}"#,
        r#"{"text":"bark: 3 unread","once":7}"#,
    ] {
        eprintln!("{says}");
        Pi::asked(LATE, says).within(150).runs(does, "");
    }
}

/// pi refuses it then, and an error that nobody catches would end pi.
#[test]
fn an_answer_that_comes_after_the_session_is_lost() {
    if !has_node() {
        return;
    }
    let does = r#"
const LOG = process.env.LOG;
await prompts("one");
is("session_shutdown", session("an-id", "tui"));
writeFileSync(`${LOG}.go`, "");
await until("the answer", () => existsSync(`${LOG}.answers`));
await pause(200);
same(told, ["one"]);
"#;
    let once = r#"{"text":"bark: you are web now","once":"bark: you are web now"}"#;
    Pi::asked(LATE, once).within(150).runs(does, "");
}

/// Such as a node that ends each time just then. bark then says the same line again, and each is a turn on somebody's
/// account.
#[test]
fn a_word_that_is_lost_each_time_costs_three_turns_and_no_more() {
    if !has_node() {
        return;
    }
    let loses = r#"#!/bin/sh
case "$*" in *--gave-up*) echo "gave up" >> "$LOG"; while read -r word; do :; done; exit 1 ;; esac
echo start >> "$LOG"
echo 'bark: a line'
while read -r word; do :; done
echo end >> "$LOG"
[ -e "$LOG.hears" ]
"#;
    let does = r#"
const ctx = session("an-id", "tui");
const hears = `${process.env.LOG}.hears`;
let turns = 0, begun = 0;
const costs = async () => {
  turns += 1;
  await until(`turn ${turns}`, () => sent.length === turns);
  // Not one straight after the other.
  if (Date.now() - begun < 390) throw new Error(`turn ${turns} came at once`);
  await is("agent_start", ctx);
  await until("the end", () => log().filter((it) => it === "end").length === turns);
  await pause(100);
  begun = Date.now();
  idle = true;
  await is("agent_settled", ctx);
};
// From then on it only says so, whenever the window is idle.
const gave_up = () => log().filter((it) => it === "gave up").length;
// With no pause before that: until then, others hear that a message wakes it.
const set = globalThis.setTimeout;
const turn_without_pause = async () => {
  const pauses = [];
  globalThis.setTimeout = (does, time, ...more) => { pauses.push(time); return set(does, time, ...more); };
  await turn(ctx);
  globalThis.setTimeout = set;
  same(pauses, []);
};
const is_over = async () => {
  await until("the word", () => gave_up() === 1);
  await pause(1_000);
  await turn_without_pause();
  await until("the word again", () => gave_up() === 2);
  await pause(1_000);
  // An extension that sends a prompt is nobody.
  does.input({ type: "input", source: "extension" }, ctx);
  await turn_without_pause();
  await until("the word once more", () => gave_up() === 3);
  same([sent.length, gave_up()], [turns, 3]);
};
is("session_start", ctx);
await costs();
await costs();
// A word that comes sets the count back, and nothing holds up the next line.
writeFileSync(hears, "");
await costs();
begun = 0;
rmSync(hears);
await costs();
await costs();
await costs();
await is_over();
// A prompt of the user begins anew: somebody is there. It costs three more turns and no more.
does.input({ type: "input", source: "interactive" }, ctx);
idle = false;
await is("agent_start", ctx);
idle = true;
begun = 0;
is("agent_settled", ctx);
await costs();
await costs();
await costs();
await until("the word after that", () => gave_up() === 4);
await pause(1_000);
same(sent.length, turns);
// Also when no turn comes of it. Then it waits after a pause.
does.input({ type: "input", source: "interactive" }, ctx);
begun = Date.now();
await costs();
// And another session.
is("session_shutdown", ctx);
is("session_start", ctx);
await until("a turn", () => sent.length === turns + 1);
is("session_shutdown", ctx);
same(gave_up(), 4);
"#;
    Pi::with(loses).runs(does, "");
}

/// A node on a busy computer may hear each word only when the turn is over. Then no word was lost.
#[test]
fn a_word_that_bark_hears_late_ends_the_giving_up() {
    if !has_node() {
        return;
    }
    let late = r#"#!/bin/sh
case "$*" in *--gave-up*) while read -r word; do :; done; exit 1 ;; esac
echo start >> "$LOG"
echo 'bark: a line'
while read -r word; do :; done
until [ -e "$LOG.hears" ]; do [ -e "$0" ] || exit; sleep 0.01; done
echo end >> "$LOG"
"#;
    let does = r#"
const ctx = session("an-id", "tui");
const hears = `${process.env.LOG}.hears`;
const count = (what) => log().filter((it) => it === what).length;
is("session_start", ctx);
for (const turns of [1, 2, 3]) {
  await until(`turn ${turns}`, () => sent.length === turns);
  await is("agent_start", ctx);
  idle = true;
  await is("agent_settled", ctx);
}
await pause(1_000);
same([sent.length, count("start"), count("end")], [3, 3, 0]);
// While the window works, nobody waits also then.
idle = false;
await is("agent_start", ctx);
writeFileSync(hears, "");
await until("the ends", () => count("end") === 3);
await pause(200);
same(count("start"), 3);
rmSync(hears);
idle = true;
await is("agent_settled", ctx);
for (const turns of [4, 5, 6]) {
  await until(`turn ${turns}`, () => sent.length === turns);
  await is("agent_start", ctx);
  idle = true;
  await is("agent_settled", ctx);
}
await pause(1_000);
same([sent.length, count("start")], [6, 6]);
// It is idle now, and no turn will end that would begin the waiting.
writeFileSync(hears, "");
await until("one more", () => sent.length === 7);
same(count("start"), 7);
is("session_shutdown", ctx);
"#;
    Pi::with(late).runs(does, "");
}

/// A word that comes after the pause would set back the count of the next line too, and that one could come again at once.
#[test]
fn nobody_waits_for_the_word_longer_than_the_pause() {
    let number = |text: &str, before: &str, after: &str| {
        let (_, rest) = text.split_once(before).expect(before);
        let (number, _) = rest.split_once(after).expect(after);
        number.replace('_', "").parse::<u64>().unwrap()
    };
    let pause = number(include_str!("../src/bark.js"), "const PAUSE = ", ";");
    let hears = include_str!("../../../crates/bark-client/src/waiter.rs");
    let hears = number(hears, "const HEARS: Duration = Duration::from_secs(", ")");
    assert!(hears * 1_000 <= pause, "{hears} s, {pause} ms");
}

/// Then it was no turn, and nobody pays for it.
#[test]
fn a_line_that_pi_refuses_does_not_count() {
    if !has_node() {
        return;
    }
    let refused = r#"#!/bin/sh
echo start >> "$LOG"
echo 'bark: a line'
read -r word && exit 0
echo end >> "$LOG"
exit 1
"#;
    let does = r#"
const ctx = session("an-id", "tui");
breaks = true;
is("session_start", ctx);
await until("four that wait", () => log().filter((it) => it === "end").length === 4);
breaks = false;
await until("a turn", () => sent.length === 1);
is("session_shutdown", ctx);
"#;
    Pi::with(refused).runs(does, "");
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
// The turn is long. One is started all the same, and ended: bark hears from it that this file runs here.
idle = false;
await is("agent_start", ctx);
await logged("start", "end");
await pause(300);
same([log().length, sent], [2, []]);
idle = true;
await is("agent_settled", ctx);
await logged("start", "end", "start", "word:taken");
same(sent.length, 1);
// Once is enough.
await is("agent_start", ctx);
await logged("start", "end", "start", "word:taken", "end");
await pause(300);
same(log().length, 5);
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
    let late = "#!/bin/sh\necho start >> \"$LOG\"\nread -r word\necho 'bark: late'\necho end >> \"$LOG\"\n";
    let pi = Pi::with(late);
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
const begun = Date.now();
is("session_start", ctx);
await pause(1_000);
if (log().length > 3) throw new Error(`${log().length} times`);
if (process.argv[2] === "again") {
  await until("a second one", () => log().length > 1);
  // Ten times the pause between them, for a busy computer.
  if (Date.now() - begun > 5_000) throw new Error(`the second one after ${Date.now() - begun} ms`);
} else same(log().length, 1);
const starts = log().length;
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
