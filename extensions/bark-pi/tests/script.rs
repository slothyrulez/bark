//! The file that pi loads, run by the Node.js that pi runs on, with a stand-in for what pi gives it.

use std::fs;
use std::process::Command;

use bark_testkit::process::run;
use serde_json::{Value, json};

/// What pi 1.11.0 has for an extension, as far as this file uses it. It starts a session with each of these ids and
/// prints what was registered.
const PI: &str = r#"
import load from "./bark.mjs";
let start;
const registered = [];
load({
  on: (event, does) => { if (event !== "session_start" || start) throw new Error(event); start = does; },
  registerMcpServer: (name, server) => registered.push([name, server]),
});
if (registered.length) throw new Error("too early");
for (const [id, mode] of JSON.parse(process.argv[2])) {
  start({}, { mode, sessionManager: { getSessionId: () => id ?? undefined } });
}
console.log(JSON.stringify(registered));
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

fn registered(sessions: &[(Value, &str)]) -> Vec<Value> {
    let folder = tempfile::tempdir().unwrap();
    let text = include_str!("../src/bark.js").replace("/the/path/of/bark", "/x/bark");
    fs::write(folder.path().join("bark.mjs"), text).unwrap();
    fs::write(folder.path().join("pi.mjs"), PI).unwrap();
    let mut node = Command::new("node");
    node.arg(folder.path().join("pi.mjs"));
    let ran = run(node.arg(json!(sessions).to_string()));
    assert!(ran.status.success(), "{ran:?}");
    serde_json::from_slice(&ran.stdout).unwrap()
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
