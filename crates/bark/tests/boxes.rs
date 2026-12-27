//! Many machines, each in a container of its own, that send each other messages while machines are
//! killed and cut off. `make boxes` runs it: it needs Docker and takes minutes.
#![cfg(target_os = "linux")] // It needs Docker on this machine and /proc.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const BARK: &str = env!("CARGO_BIN_EXE_bark");

/// Its C library is not newer than the one that bark is built with here.
const IMAGE: &str = "ubuntu:24.04";

/// Holds this computer's name and the id of the test's process, so that a later run can tell what was
/// left behind. The name, because Docker may be on another computer, or shared with one.
const LABEL: &str = "bark.boxes";

/// Boxes end by themselves after this many seconds, if the test was killed.
const LIFE: &str = "3600";

/// How long a call may take. The session is given up then.
const PATIENCE: Duration = Duration::from_secs(20);

/// Between two rounds of messages from one box to all others.
const PACE: Duration = Duration::from_millis(200);

/// How long the last messages may take, once everything runs again.
const SETTLING: Duration = Duration::from_secs(120);

// What was sent, and what arrived.

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fate {
    /// bark took it, under this id.
    Taken(String),
    /// The call failed: it may arrive, but only once.
    Unknown,
    /// bark said at once that it does not take it.
    Refused,
}

#[derive(Default)]
struct Ledger {
    /// By sender, receiver and number.
    sent: BTreeMap<(usize, usize, u64), Fate>,
    /// By receiver: id, sender and number, in the order in which the inbox first listed them.
    arrived: BTreeMap<usize, Vec<(String, usize, u64)>>,
    /// What a sender was told about a message of its own, by id. Nothing here gives bark a reason to:
    /// all are paired, no mailbox is full, and no message is old.
    told: BTreeMap<String, String>,
    /// How many calls the kills may have broken off: one each.
    kills: usize,
    /// What was seen that must not happen.
    wrong: Vec<String>,
}

impl Ledger {
    /// What bark has taken, and neither its receiver nor its sender has heard of since.
    fn open(&self) -> Vec<(usize, usize, u64)> {
        let arrived: HashSet<_> = self.arrived.values().flatten().map(|(id, ..)| id).collect();
        let is_open = |fate: &Fate| match fate {
            Fate::Taken(id) => !arrived.contains(id) && !self.told.contains_key(id),
            _ => false,
        };
        let sent = self.sent.iter().filter(|(_, fate)| is_open(fate));
        sent.map(|(key, _)| *key).collect()
    }

    /// Everything that is wrong at the end. Nothing, if all is well.
    fn faults(&self) -> Vec<String> {
        let mut faults = self.wrong.clone();
        for (id, what) in &self.told {
            faults.push(format!("its sender was told: {what}, {id}"));
        }
        for ((from, to, number), _) in self.sent.iter().filter(|(_, it)| **it == Fate::Refused) {
            faults.push(format!("refused: {number} from {from} to {to}"));
        }
        // By sender and number: one call sends to all others.
        let unknown = self.sent.iter().filter(|(_, fate)| **fate == Fate::Unknown);
        let unknown: HashSet<_> = unknown
            .map(|((from, _, number), _)| (from, number))
            .collect();
        if unknown.len() > self.kills {
            let (calls, kills) = (unknown.len(), self.kills);
            faults.push(format!("{calls} calls failed, with {kills} kills"));
        }
        for (from, to, number) in self.open() {
            faults.push(format!("lost: {number} from {from} to {to}"));
        }
        for (to, arrived) in &self.arrived {
            let mut last = HashMap::new();
            for (id, from, number) in arrived {
                let what = format!("{number} from {from} to {to}");
                match self.sent.get(&(*from, *to, *number)) {
                    None => faults.push(format!("never sent: {what}")),

                    Some(Fate::Taken(sent)) if sent != id => {
                        faults.push(format!("under another id: {what}"));
                    }
                    Some(_) => {}
                }

                match last.insert(from, number) {
                    Some(before) if before == number => faults.push(format!("twice: {what}")),
                    Some(before) if before > number => {
                        faults.push(format!("after {before}: {what}"));
                    }
                    _ => {}
                }
            }
        }
        faults
    }
}

#[test]
fn the_ledger_sees_what_is_wrong() {
    let ledger = |arrived: &[(&str, u64)]| {
        let sent = [
            (1, Fate::Taken("a".into())),
            (2, Fate::Unknown),
            (3, Fate::Taken("c".into())),
        ];
        let arrived = arrived
            .iter()
            .map(|(id, number)| ((*id).into(), 0, *number));
        Ledger {
            sent: sent.map(|(number, fate)| ((0, 1, number), fate)).into(),
            arrived: [(1, arrived.collect())].into(),
            kills: 1,
            ..Ledger::default()
        }
    };
    let faults = |arrived: &[(&str, u64)]| ledger(arrived).faults();
    let none: [&str; 0] = [];
    assert_eq!(faults(&[("a", 1), ("c", 3)]), none);
    assert_eq!(faults(&[("a", 1), ("b", 2), ("c", 3)]), none);
    assert_eq!(faults(&[("a", 1)]), ["lost: 3 from 0 to 1"]);
    let twice = faults(&[("a", 1), ("b", 2), ("x", 2), ("c", 3)]);
    assert_eq!(twice, ["twice: 2 from 0 to 1"]);
    let turned = faults(&[("c", 3), ("a", 1)]);
    assert_eq!(turned, ["after 3: 1 from 0 to 1"]);
    let other = faults(&[("x", 1), ("a", 1), ("c", 3)]);
    let expected = ["under another id: 1 from 0 to 1", "twice: 1 from 0 to 1"];
    assert_eq!(other, expected);
    let never = faults(&[("a", 1), ("c", 3), ("e", 5)]);
    assert_eq!(never, ["never sent: 5 from 0 to 1"]);

    let all = [("a", 1), ("c", 3)];
    let mut refused = ledger(&all);
    refused.sent.insert((0, 1, 4), Fate::Refused);
    assert_eq!(refused.faults(), ["refused: 4 from 0 to 1"]);
    let mut told = ledger(&[("a", 1)]);
    told.told.insert("c".into(), "refused".into());
    let expected = ["its sender was told: refused, c"];
    assert_eq!(told.faults(), expected);
    let mut failed = ledger(&all);
    failed.sent.insert((0, 2, 2), Fate::Unknown);
    assert_eq!(failed.faults(), none, "the same call");
    failed.sent.insert((0, 1, 4), Fate::Unknown);
    assert_eq!(failed.faults(), ["2 calls failed, with 1 kills"]);
}

// The boxes.

fn docker(args: &[&str]) -> Output {
    let mut command = Command::new("docker");
    command.args(args).stdin(Stdio::null());
    command.output().expect("docker is installed")
}

/// What it says.
#[track_caller]
fn works(args: &[&str]) -> String {
    let ran = docker(args);
    assert!(ran.status.success(), "docker {args:?}: {ran:?}");
    String::from_utf8(ran.stdout).unwrap().trim().into()
}

/// The containers and the network of this run. Only these are ever touched.
struct Boxes {
    network: String,
    ids: Vec<String>,
}

impl Drop for Boxes {
    fn drop(&mut self) {
        for id in &self.ids {
            docker(&["rm", "--force", "--volumes", id]);
        }
        docker(&["network", "rm", &self.network]);
    }
}

fn computer() -> String {
    let name = std::fs::read_to_string("/proc/sys/kernel/hostname");
    name.expect("this computer has a name").trim().into()
}

/// What runs left behind that were killed. Whatever has the label is ours.
fn sweep() {
    let left = |kind: &[&str], format: &str| {
        let filter = format!("label={LABEL}");
        let listed = [kind, &["--filter", &filter, "--format", format]].concat();
        let listed = works(&listed);
        let its = listed.lines().filter_map(|line| line.split_once(' '));
        let own = format!("{}:", computer());
        let over = its.filter(|(_, run)| {
            let pid = run.strip_prefix(&own);
            pid.is_some_and(|pid| !std::path::Path::new(&format!("/proc/{pid}")).exists())
        });
        over.map(|(id, _)| id.to_owned()).collect::<Vec<_>>()
    };
    let format = format!("{{{{.ID}}}} {{{{.Label \"{LABEL}\"}}}}");
    // Also those that do not run: a box that was killed just then, or one whose time was over.
    for id in left(&["container", "ls", "--all"], &format) {
        docker(&["rm", "--force", "--volumes", &id]);
    }
    for id in left(&["network", "ls"], &format) {
        docker(&["network", "rm", &id]);
    }
}

impl Boxes {
    fn new(many: usize) -> Self {
        sweep();
        let pid = std::process::id();
        let label = format!("{LABEL}={}:{pid}", computer());
        // Internal: no way out to the internet or to the other networks of this computer.
        let make = |third: u32| {
            let subnet = format!("10.213.{third}.0/24");
            let name = format!("bark-boxes-{pid}");
            let made = docker(&[
                "network",
                "create",
                "--internal",
                "--label",
                &label,
                "--subnet",
                &subnet,
                &name,
            ]);
            made.status.success().then_some((third, name))
        };
        let (third, network) = (0..20).find_map(make).expect("a free network");
        let mut boxes = Self {
            network,
            ids: Vec::new(),
        };
        for number in 0..many {
            let ip = format!("10.213.{third}.{}", number + 10);
            let name = format!("bark-box-{pid}-{number}");
            let program = format!("type=bind,source={BARK},target=/usr/local/bin/bark,readonly");
            let start = format!(
                "umask 077; mkdir -p /bark/config; echo 'listen = \"{ip}\"' > /bark/config/config.toml; \
                 exec sleep {LIFE}"
            );
            let id = works(&[
                "run",
                "--detach",
                "--init",
                "--label",
                &label,
                "--name",
                &name,
                "--network",
                &boxes.network,
                "--ip",
                &ip,
                "--mount",
                &program,
                "--cpus",
                "1",
                "--memory",
                "256m",
                "--pids-limit",
                "200",
                "--cap-drop",
                "ALL",
                "--security-opt",
                "no-new-privileges",
                "--tmpfs",
                "/run:mode=0755",
                "--env",
                "BARK_CONFIG_DIR=/bark/config",
                "--env",
                "BARK_DATA_DIR=/bark/data",
                "--env",
                "BARK_RUNTIME_DIR=/run/bark",
                IMAGE,
                "sh",
                "-c",
                &start,
            ]);
            boxes.ids.push(id);
        }
        boxes
    }

    fn bark(&self, number: usize, args: &[&str]) -> Output {
        docker(&[&["exec", &self.ids[number], "bark"], args].concat())
    }

    /// With the real commands. Box 3 calls box 5 `m5`.
    fn pair(&self, one: usize, other: usize) {
        let mut inviting = Command::new("docker")
            .args([
                "exec",
                &self.ids[one],
                "bark",
                "invite",
                &format!("m{other}"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut says = BufReader::new(inviting.stdout.take().unwrap());
        let mut said = String::new();
        while !said.contains("Waiting") {
            assert_ne!(says.read_line(&mut said).unwrap(), 0, "it ended: {said}");
        }
        let mut words = said.split_whitespace();
        let code = words.find(|word| word.starts_with("bark1_"));
        let code = code.expect("a code").to_owned();
        let joined = self.bark(other, &["join", &code, &format!("m{one}")]);
        assert!(joined.status.success(), "{other} joins {one}: {joined:?}");
        says.read_to_string(&mut said).unwrap();
        assert!(inviting.wait().unwrap().success(), "{said}");
    }

    /// As if somebody pulled the plug, though the disk keeps what was written.
    fn kill(&self, number: usize) {
        works(&["kill", &self.ids[number]]);
    }

    fn start(&self, number: usize) {
        works(&["start", &self.ids[number]]);
    }

    fn cut(&self, number: usize) {
        works(&["network", "disconnect", &self.network, &self.ids[number]]);
    }

    fn connect(&self, number: usize, ip: &str) {
        works(&[
            "network",
            "connect",
            "--ip",
            ip,
            &self.network,
            &self.ids[number],
        ]);
    }

    fn ip(&self, number: usize) -> String {
        let format = format!(
            "{{{{(index .NetworkSettings.Networks \"{}\").IPAddress}}}}",
            self.network
        );
        works(&["inspect", "--format", &format, &self.ids[number]])
    }

    /// For whoever has to find out what went wrong.
    fn tell(&self) {
        for number in 0..self.ids.len() {
            let status = self.bark(number, &["status"]);
            let log = docker(&[
                "exec",
                &self.ids[number],
                "tail",
                "-n",
                "20",
                "/bark/data/node.log",
            ]);
            for said in [status, log] {
                let text = String::from_utf8_lossy(&said.stdout).into_owned();
                eprintln!("== box {number}\n{text}");
            }
        }
    }
}

// The agents.

/// A session of box N, called `boxN`. Each call says `None` once the session is lost.
struct Agent {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    asked: u64,
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Agent {
    fn enter(container: &str, number: usize) -> Option<Self> {
        let folder = format!("CLAUDE_PROJECT_DIR=/src/box{number}");
        let mut child = Command::new("docker")
            .args([
                "exec",
                "-i",
                "--env",
                &folder,
                "--env",
                "CLAUDE_CODE_ENTRYPOINT=cli",
            ])
            .args([container, "bark", "mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let (sender, lines) = channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut agent = Self {
            child,
            input,
            lines,
            asked: 0,
        };
        agent.ask(
            "initialize",
            &json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "claude-code", "version": "2.1.353"},
            }),
        )?;
        let ready = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        writeln!(agent.input, "{ready}").ok()?;
        let who = agent.call("who", &json!({}))?;
        who.starts_with(&format!("You are box{number}."))
            .then_some(agent)
    }

    fn ask(&mut self, method: &str, params: &Value) -> Option<Value> {
        self.asked += 1;
        let request =
            json!({"jsonrpc": "2.0", "id": self.asked, "method": method, "params": params});
        writeln!(self.input, "{request}").ok()?;
        let line = self.lines.recv_timeout(PATIENCE).ok()?;
        let reply: Value = serde_json::from_str(&line).ok()?;
        (reply["id"] == self.asked).then_some(reply)
    }

    /// `None` also if the tool says that it failed.
    fn call(&mut self, tool: &str, arguments: &Value) -> Option<String> {
        let reply = self.ask("tools/call", &json!({"name": tool, "arguments": arguments}))?;
        let result = &reply["result"];
        let text = result["content"][0]["text"].as_str()?;
        (result["isError"] != true).then(|| text.to_owned())
    }

    /// One message to each other box.
    fn send(&mut self, own: usize, many: usize, number: u64, ledger: &Mutex<Ledger>) -> Option<()> {
        let others: Vec<_> = (0..many).filter(|other| *other != own).collect();
        let to: Vec<_> = others.iter().map(|it| format!("box{it}@m{it}")).collect();
        {
            // Before it is sent: it may arrive before the answer.
            let mut ledger = ledger.lock().unwrap();
            for other in &others {
                ledger.sent.insert((own, *other, number), Fate::Unknown);
            }
        }
        let text = format!("{own} {number}");
        let said = self.call("send", &json!({"to": to, "text": text}))?;
        let mut ledger = ledger.lock().unwrap();
        if said.lines().count() != others.len() {
            ledger.wrong.push(format!("an answer to a send: {said}"));
        }
        for (other, line) in others.iter().zip(said.lines()) {
            let fate = match line.rsplit_once(", id ") {
                Some((_, id)) => Fate::Taken(id.trim().into()),
                None if line.contains(": refused") => Fate::Refused,
                None => {
                    ledger.wrong.push(format!("an answer to a send: {line}"));
                    continue;
                }
            };
            ledger.sent.insert((own, *other, number), fate);
        }
        Some(())
    }

    /// Reads and acknowledges what waits. `done` are the ids that bark has said it ended.
    fn read(
        &mut self,
        own: usize,
        done: &mut HashSet<String>,
        ledger: &Mutex<Ledger>,
    ) -> Option<usize> {
        let text = self.call("inbox", &json!({}))?;
        let Ok(inbox) = serde_json::from_str::<Value>(&text) else {
            return Some(0);
        };
        let listed = |key: &str| inbox[key].as_array().cloned().unwrap_or_default();
        let mut ids = Vec::new();
        {
            let mut ledger = ledger.lock().unwrap();
            for message in listed("messages") {
                let id = message["id"].as_str()?.to_owned();
                let words = message["text"].as_str()?.split_once(' ')?;
                let (from, number): (usize, u64) = (words.0.parse().ok()?, words.1.parse().ok()?);
                if message["from"] != format!("box{from}@m{from}") {
                    ledger
                        .wrong
                        .push(format!("shown as from another: {message}"));
                }
                if done.contains(&id) {
                    ledger
                        .wrong
                        .push(format!("listed after it ended: {message}"));
                }
                let arrived = ledger.arrived.entry(own).or_default();
                // Until the ack is through it is listed again, under the same id.
                if !arrived.iter().rev().any(|(known, ..)| *known == id) {
                    arrived.push((id.clone(), from, number));
                }
                ids.push(id);
            }
            for notice in listed("notices") {
                let id = notice["id"].as_str()?.to_owned();
                ledger.told.insert(id.clone(), notice["what"].to_string());
                ids.push(id);
            }
        }
        if !ids.is_empty() {
            self.call("ack", &json!({"ids": ids}))?;
            done.extend(ids.iter().cloned());
        }
        Some(ids.len())
    }
}

/// Lives until `over`. A lost session is followed by another one, as when somebody resumes it.
fn live(
    container: &str,
    own: usize,
    many: usize,
    sends: &AtomicBool,
    over: &AtomicBool,
    ledger: &Mutex<Ledger>,
) {
    let mut done = HashSet::new();
    let mut agent = None;
    let mut number = 0;
    let mut next = Instant::now();
    while !over.load(Ordering::Relaxed) {
        let Some(it) = &mut agent else {
            agent = Agent::enter(container, own);
            if agent.is_none() {
                sleep(Duration::from_millis(200));
            }
            continue;
        };
        let mut lives = true;
        if sends.load(Ordering::Relaxed) && Instant::now() >= next {
            number += 1;
            next = Instant::now() + PACE;
            lives = it.send(own, many, number, ledger).is_some();
        }
        match it.read(own, &mut done, ledger) {
            Some(0) => sleep(Duration::from_millis(50)),
            Some(_) => {}
            None => lives = false,
        }
        if !lives {
            agent = None;
        }
    }
}

fn setting(name: &str, usual: u64) -> u64 {
    std::env::var(name).map_or(usual, |value| value.parse().expect(name))
}

#[test]
#[ignore = "needs Docker and takes minutes: make boxes"]
fn every_message_arrives_once_while_boxes_are_killed_and_cut_off() {
    let many = usize::try_from(setting("BOXES", 5)).unwrap();
    let time = Duration::from_secs(setting("BOXES_SECONDS", 60));
    assert!((2..=20).contains(&many), "BOXES is from 2 to 20");
    let start = Instant::now();
    let boxes = Boxes::new(many);
    for one in 0..many {
        for other in one + 1..many {
            boxes.pair(one, other);
        }
    }
    eprintln!("{many} boxes are paired after {:?}", start.elapsed());

    // bark refuses a name that it has never seen, so each needs its mailbox before the first message.
    for (own, container) in boxes.ids.iter().enumerate() {
        assert!(Agent::enter(container, own).is_some(), "box {own}");
    }

    let ledger = Arc::new(Mutex::new(Ledger::default()));
    let (sends, over) = (
        Arc::new(AtomicBool::new(true)),
        Arc::new(AtomicBool::new(false)),
    );
    let agents: Vec<_> = (0..many)
        .map(|own| {
            let (sends, over, ledger) =
                (Arc::clone(&sends), Arc::clone(&over), Arc::clone(&ledger));
            let container = boxes.ids[own].clone();
            std::thread::spawn(move || live(&container, own, many, &sends, &over, &ledger))
        })
        .collect();

    let until = Instant::now() + time;
    let ips: Vec<_> = (0..many).map(|number| boxes.ip(number)).collect();
    // A cut of 20 s is longer than a connection lives without an answer.
    for (turn, seconds) in [3, 3, 1, 20].into_iter().cycle().enumerate() {
        sleep(Duration::from_secs(3));
        if Instant::now() >= until {
            break;
        }
        let number = turn % many;
        match turn % 2 {
            0 => {
                eprintln!("box {number} is killed for {seconds} s");
                ledger.lock().unwrap().kills += 1;
                boxes.kill(number);
                sleep(Duration::from_secs(seconds));
                boxes.start(number);
            }
            _ => {
                eprintln!("box {number} is cut off for {seconds} s");
                boxes.cut(number);
                sleep(Duration::from_secs(seconds));
                boxes.connect(number, &ips[number]);
            }
        }
    }

    sends.store(false, Ordering::Relaxed);
    let calm = Instant::now();
    // The last call of each may still be on its way.
    sleep(Duration::from_secs(3));
    while !ledger.lock().unwrap().open().is_empty() && calm.elapsed() < SETTLING {
        sleep(Duration::from_millis(200));
    }
    eprintln!("the last message was there after {:?}", calm.elapsed());
    // Time for one that comes twice.
    sleep(Duration::from_secs(3));
    over.store(true, Ordering::Relaxed);
    for agent in agents {
        agent.join().unwrap();
    }

    let ledger = ledger.lock().unwrap();
    let mut faults = ledger.faults();
    let mut agents: Vec<_> = (0..many)
        .map(|own| Agent::enter(&boxes.ids[own], own))
        .collect();
    for (own, agent) in agents.iter_mut().enumerate() {
        let taken = |((from, ..), fate): &(&(usize, _, _), &Fate)| {
            *from == own && matches!(fate, Fate::Taken(_))
        };
        if ledger.sent.iter().filter(taken).count() <= many {
            faults.push(format!("box {own} sent next to nothing"));
        }
        let who = agent.as_mut().and_then(|it| it.call("who", &json!({})));
        let who = who.unwrap_or_default();
        for other in (0..many).filter(|other| *other != own) {
            if !who.contains(&format!("box{other}@m{other}")) {
                faults.push(format!("box {own} does not see box {other}: {who}"));
            }
        }
        let checked = boxes.bark(own, &["log", "--check"]);
        if !checked.status.success() {
            faults.push(format!("the history of box {own}: {checked:?}"));
        }
    }
    let count = |is: fn(&Fate) -> bool| ledger.sent.values().filter(|fate| is(fate)).count();
    eprintln!(
        "{} taken, {} of unknown fate, {} arrived",
        count(|fate| matches!(fate, Fate::Taken(_))),
        count(|fate| *fate == Fate::Unknown),
        ledger.arrived.values().map(Vec::len).sum::<usize>(),
    );
    if !faults.is_empty() {
        boxes.tell();
        let shown = faults.iter().take(30).cloned().collect::<Vec<_>>();
        panic!("{} faults:\n{}", faults.len(), shown.join("\n"));
    }
}
