//! `bark report`: one file that shows what happened, and nothing private.

mod place;
mod server;

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use bark_testkit::process;
use place::Place;
use serde_json::{Value, json};
use server::Server;
use tempfile::TempDir;

/// The user, and whatever the user gave a name.
const PRIVATE: &str = "zebra";

struct User {
    place: Place,
    root: TempDir,
    /// bark and its extensions, in a folder of their own.
    programs: TempDir,
}

impl User {
    fn new() -> Self {
        Self::with(&["claude"])
    }

    /// With the extensions for these agents next to bark, as Cargo built them.
    fn with(agents: &[&str]) -> Self {
        let user = Self {
            place: Place::new(),
            root: tempfile::tempdir().unwrap(),
            programs: place::beside(agents),
        };
        user.place.folders.prepare().unwrap();
        for folder in ["zebra-home", "bin", "here"] {
            fs::create_dir(user.path(folder)).unwrap();
        }
        user.claude("echo '2.1.7 (Claude Code)'");
        user
    }

    fn path(&self, path: &str) -> PathBuf {
        self.root.path().join(path)
    }

    fn claude(&self, does: &str) {
        let does = format!("#!/bin/sh\n{does}\n");
        process::write_program(&self.path("bin/claude"), &does);
    }

    fn bark(&self) -> PathBuf {
        self.programs.path().join("bark")
    }

    /// A program next to bark that does this, and notes each time with what it was started.
    fn beside(&self, name: &str, does: &str) -> PathBuf {
        let program = self.programs.path().join(name);
        let does = format!("#!/bin/sh\necho \"$*\" >> \"$0.calls\"\n{does}\n");
        process::write_program(&program, &does);
        program
    }

    /// An extension of that name, which says this about its agent program.
    fn extension(&self, name: &str, state: &str) -> PathBuf {
        let does = format!(
            "case \"$*\" in\n--version) echo '{name} 1.2.3 (abc1234)'; echo 'bark extension 1' ;;\n\
            \"--bark {} state\") {state} ;;\n*) exit 9 ;;\nesac",
            self.bark().display()
        );
        self.beside(name, &does)
    }

    /// With what a program next to bark was started.
    fn calls(&self, name: &str) -> Vec<String> {
        let calls = fs::read_to_string(self.programs.path().join(format!("{name}.calls")));
        calls
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn configure(&self, config: &str) {
        fs::write(self.place.folders.config.join("config.toml"), config).unwrap();
    }

    fn run(&self) -> Output {
        self.run_as(&self.bark())
    }

    /// With bark started by this path.
    fn run_as(&self, bark: &Path) -> Output {
        process::run(self.command(bark).arg("report"))
    }

    fn command(&self, bark: &Path) -> Command {
        let mut command = Command::new(bark);
        command.envs(self.place.environment());
        command.env("HOME", self.path("zebra-home"));
        command
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME");
        command.env("USER", "zebra").env("HOSTNAME", "zebra-desk");
        command.env(
            "PATH",
            format!("{}:/usr/bin:/bin", self.path("bin").display()),
        );
        command.current_dir(self.path("here"));
        command
    }

    /// What is in the file, which must be the only one.
    fn report(&self) -> String {
        self.report_of(self.command(&self.bark()).arg("report"))
    }

    /// The same of a bark that is started so.
    fn report_of(&self, bark: &mut Command) -> String {
        let ran = process::run(bark);
        assert!(ran.status.success(), "{ran:?}");
        let mut files = fs::read_dir(self.path("here")).unwrap();
        let file = files.next().unwrap().unwrap().path();
        assert!(files.next().is_none());
        let said = String::from_utf8(ran.stdout).unwrap();
        assert!(
            said.contains(file.file_name().unwrap().to_str().unwrap()),
            "{said}"
        );
        let report = fs::read_to_string(&file).unwrap();
        fs::remove_file(file).unwrap();
        assert!(!report.to_lowercase().contains(PRIVATE), "{report}");
        report
    }
}

/// Answers each question until the test is over.
fn node(place: &Place, answers: Vec<(&'static str, Value)>) {
    let listener = UnixListener::bind(place.folders.socket()).unwrap();
    std::thread::spawn(move || {
        while let Ok((mut client, _)) = listener.accept() {
            let mut question = String::new();
            let mut lines = BufReader::new(client.try_clone().unwrap());
            lines.read_line(&mut question).unwrap();
            let answer = answers.iter().find(|(word, _)| question.contains(word));
            let unknown =
                json!({"failed": "not a request that this version of bark knows (column 9)"});
            let answer = answer.map_or(&unknown, |(_, answer)| answer);
            let _ = writeln!(client, "{answer}");
        }
    });
}

fn has(report: &str, line: &str) {
    assert!(
        report.lines().any(|its| its == line),
        "{line:?} is not in\n{report}"
    );
}

fn holds(report: &str, part: &str) {
    assert!(report.contains(part), "{part:?} is not in\n{report}");
}

#[test]
fn nothing_private_is_in_it() {
    let user = User::new();
    let key = |by: u8| bark_proto::SigningKey::from_bytes(&[by; 32]).machine_key();
    let ids: Vec<_> = (0..3).map(|_| bark_proto::MessageId::random()).collect();
    let status = json!({"status": {
        "machine": key(1),
        "log": {"Ok": "/home/zebra/node.log"},
        "history": {"steps": 7, "since": 0, "checked": [0, {"position": 3, "why": "missing"}]},
        "link": {"closed": "cannot listen on 192.0.2.1:7710: zebra0 is down"},
        "mailboxes": [
            [{"name": "zebra-web", "unread": 1, "waiting": 2, "conversation": "zebra-talk"}, "running"],
            [{"name": "zebra-api", "unread": 0, "waiting": 0}, "away"],
        ],
        "queues": [{"to": "zebra-db", "to_machine": key(2), "messages": 4, "since": 0,
            "held_back": "mailbox_full"}],
        "machines": [{"label": "zebra-lap", "key": key(2), "address": "192.0.2.7:7710",
            "is_connected": false, "why": "there is no answer from zebra-lap at 192.0.2.7", "since": 0}],
    }});
    let track = |id, from: &str, by, to: &str, at| {
        json!({"id": id, "from": from, "from_machine": key(by), "to": to, "to_machine": key(at),
            "bytes": 5, "behind": null, "in_reply_to": ids[0],
            "steps": [[1000, "queued"], [2000, {"held_back": "mailbox_full"}]]})
    };
    let log = json!({"log": [
        track(ids[0], "zebra-web", 1, "zebra-api", 1),
        track(ids[1], "zebra-db", 2, "zebra-web", 1),
        track(ids[2], "zebra-web", 3, "zebra-web", 1),
    ]});
    node(
        &user.place,
        vec![
            ("log", log),
            ("status", status),
            ("version", json!({"version": "9.9.9 (zebra)"})),
        ],
    );
    user.configure("listen = \"192.0.2.1:7000\"\nmessage_ttl = \"12h\"\n");
    let lines = [
        "2026-12-23 09:30:00+01:00 bark node: packets from 192.0.2.99, which is no paired machine, were ignored".into(),
        format!("2026-12-23 09:30:01+01:00 bark node: machine {} takes too long to read, so its connection is closed", key(2)),
        format!("2026-12-23 09:30:02+01:00 bark node: machine {} handed over message {}, zebra", key(4), ids[1]),
        "2026-12-23 09:30:03+01:00 bark node: cannot use /home/zebra/x: Permission denied (os error 13)".into(),
        "thread 'zebra' panicked at crates/bark-node/src/node.rs:12:5:".into(),
        "Zebra=1 (ZEBRA) \"zebra\" zebra@desk zebra: \u{1b}[2J zébra".into(),
    ];
    fs::write(user.place.folders.log(), lines.join("\n") + "\n").unwrap();
    fs::write(
        user.path("zebra-home/.claude.json"),
        "{\"mcpServers\": zebra",
    )
    .unwrap();

    let report = user.report();
    for part in ["192.0.2", "desk", "/home", "talk", "\u{1b}"] {
        assert!(!report.contains(part), "{part} is in\n{report}");
    }
    for by in 1..=4 {
        assert!(!report.contains(&key(by).to_string()), "{report}");
    }
    for id in &ids {
        assert!(!report.contains(&id.to_string()), "{report}");
    }

    let own = format!("bark-claude: {}", own());
    for line in [
        own.as_str(),
        "bark-claude, agent program: 2.1.7",
        "Node: 9.9.9 (***)",
        "listen: set, port 7000",
        "message_ttl: 43200 s",
        "Link: NOT open: cannot listen on address-1: *** is down",
        "  machine-2: not connected (there is no answer from *** at address-2)",
        "  session-1: running, 1 unread, 2 waiting",
        "  session-2: away, 0 unread, 0 waiting",
        "  session-3@machine-2: 4 messages, since 1970-01-01T00:00:00.000Z, its mailbox is full",
        "message-1: session-1 to session-2, 5 bytes, answers message-1",
        "message-2: session-3@machine-2 to session-1, 5 bytes, answers message-1",
        // The same name on another machine is another session.
        "message-3: session-4@machine-3 to session-1, 5 bytes, answers message-1",
        "  1970-01-01T00:00:01.000Z  queued",
        "  1970-01-01T00:00:02.000Z  held back: its mailbox is full",
        "2026-12-23T08:30:00Z bark node: packets from address-3, which is no paired machine, were ignored",
        "2026-12-23T08:30:01Z bark node: machine machine-2 takes too long to read, so its connection is closed",
        "2026-12-23T08:30:02Z bark node: machine key-1 handed over message message-2, ***",
        "2026-12-23T08:30:03Z bark node: cannot use ***: Permission denied (os error 13)",
        "thread '***' panicked at crates/bark-node/src/node.rs:12:5:",
    ] {
        has(&report, line);
    }
}

#[test]
fn it_can_be_followed_when_a_real_node_runs() {
    let user = User::new();
    let mut web = Server::ready(&user.place, "/src/zebra-web");
    let mut api = Server::ready(&user.place, "/src/zebra-api");
    // Only then do both have a mailbox.
    assert_eq!(
        (web.name(), api.name()),
        ("zebra-web".into(), "zebra-api".into())
    );
    web.works(
        "send",
        json!({"to": "zebra-api", "text": "zebra says hello"}),
    );
    let report = user.report();
    has(&report, "  session-1: running, 1 unread, 1 waiting");
    has(&report, "  session-2: running, 0 unread, 0 waiting");
    has(&report, "message-1: session-2 to session-1, 16 bytes");
    has(&report, "Link: off");
    has(&report, "Machines: none");
    has(&report, "listen: not set");
    drop(api);
}

/// That may be the bug.
#[test]
fn it_works_without_a_node() {
    let user = User::new();
    fs::write(
        user.place.folders.log(),
        "2026-12-23 09:30:00+00:00 bark node: the database failed: zebra\n",
    )
    .unwrap();
    let report = user.report();
    has(&report, "The node is not running.");
    has(
        &report,
        "2026-12-23T09:30:00Z bark node: the database failed: ***",
    );
    assert!(user.place.nodes().is_empty(), "it starts none");
}

#[test]
fn it_works_when_the_node_is_silent() {
    let user = User::new();
    let silent = UnixListener::bind(user.place.folders.socket()).unwrap();
    has(
        &user.report(),
        "the node did not answer in 5 seconds. It runs, so this computer or its disk may be busy. Try again",
    );
    silent.set_nonblocking(true).unwrap();
    let asked = std::iter::from_fn(|| silent.accept().ok()).count();
    assert_eq!(asked, 1, "it asks only once");
}

/// bark, its node and each extension say which one they are in the same form, and the same rule shows it:
/// a version, and in brackets the commit that it was built from. Whatever else stands there is hidden.
#[test]
fn the_version_of_the_node_is_shown_as_that_of_an_extension() {
    for (says, shown) in [
        ("0.2.0", "0.2.0"),
        ("0.2.0 (14df550)", "0.2.0 (14df550)"),
        ("0.2.0 (14df550-dirty)", "0.2.0 (14df550-dirty)"),
        ("0.3.0-rc.1 (abc1234)", "0.3.0-rc.1 (abc1234)"),
        ("0.3.0-zebra.1 (abc1234)", "0.3.0-*** (abc1234)"),
        ("0.2.0 (zebra)", "0.2.0 (***)"),
        ("0.2.0 (abc12)", "0.2.0 (***)"),
        ("0.2.0 (192.0.2.77)", "0.2.0 (***)"),
        ("0.2.0 (abc1234) zebra", "0.2.0 (***)"),
        ("0.2.0 abc1234", "0.2.0 (***)"),
        ("192.0.2.77", "***"),
        ("192.0.2.77 (abc1234)", "*** (abc1234)"),
        ("zebra", "***"),
        ("", "***"),
    ] {
        let user = User::new();
        node(&user.place, vec![("version", json!({"version": says}))]);
        has(&user.report(), &format!("Node: {shown}"));
    }
}

/// Which one this build says it is: with the commit, if whoever built it named one.
fn own() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("BARK_COMMIT") {
        None | Some("") => version.to_owned(),
        Some(commit) => format!("{version} ({commit})"),
    }
}

/// As whoever built it named the commit: `make install` says `-dirty` when files were changed.
#[test]
fn it_says_which_bark_it_is() {
    has(&User::new().report(), &format!("bark: {}", own()));
}

#[test]
fn it_works_with_an_older_node() {
    let user = User::new();
    let own = bark_proto::SigningKey::from_bytes(&[1; 32]).machine_key();
    let status = json!({"status": {"machine": own, "queues": [], "log": null, "history": null,
        "link": null, "mailboxes": []}});
    node(&user.place, vec![("status", status)]);
    let report = user.report();
    has(&report, "Node: does not say, so it is an older one");
    has(
        &report,
        "The node does not know this question, so it is an older one.",
    );
}

#[test]
fn it_says_what_is_wrong_in_claude_code() {
    let user = User::new();
    let home = user.path("zebra-home");
    let report = user.report();
    has(&report, "Server: missing");
    has(&report, "Hooks: not as `bark setup` makes them");
    fs::create_dir(home.join(".claude")).unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"disableAllHooks": true}"#,
    )
    .unwrap();
    let server = json!({"mcpServers": {"bark": {"command": "/home/zebra/bark", "args": ["mcp"]}}});
    fs::write(home.join(".claude.json"), server.to_string()).unwrap();
    let report = user.report();
    has(&report, "Server: starts another bark than this one");
    has(&report, "All hooks are turned off (`disableAllHooks`).");
    // Files of nothing. 4 MiB are read, and are no settings. One byte more is too long for a report, and
    // that is said in words that are shown.
    for (length, stands) in [
        (4 * 1024 * 1024, "not understood"),
        (4 * 1024 * 1024 + 1, "not looked at, the file is too long"),
    ] {
        for file in [".claude/settings.json", ".claude.json"] {
            let file = fs::File::create(home.join(file)).unwrap();
            file.set_len(length).unwrap();
        }
        let report = user.report();
        has(&report, &format!("Server: {stands}"));
        has(&report, &format!("Hooks: {stands}"));
    }
}

/// After `bark setup --write`, with a `claude` that keeps the server as the real one does.
#[test]
fn it_says_that_claude_code_is_set_up() {
    let user = User::new();
    user.claude(
        "case \"$1 $2\" in\n'--version '*) echo '2.1.7 (Claude Code)' ;;\n'mcp add')\n\
        echo \"{\\\"mcpServers\\\":{\\\"bark\\\":{\\\"type\\\":\\\"stdio\\\",\\\"command\\\":\\\"$7\\\",\\\"args\\\":[\\\"$8\\\"]}}}\" \\\n\
        > \"$HOME/.claude.json\" ;;\nesac",
    );
    let set = process::run(user.command(&user.bark()).args(["setup", "--write"]));
    assert!(set.status.success(), "{set:?}");
    let report = user.report();
    holds(
        &report,
        "== bark-claude\n\nServer: starts this bark\nHooks: as `bark setup` makes them\nRule for received files: there\n\n== ",
    );
    // Set up by a link to this bark: every word of what is said then is shown too.
    let link = user.path("link/bark");
    fs::create_dir(user.path("link")).unwrap();
    std::os::unix::fs::symlink(user.bark(), &link).unwrap();
    for file in [".claude.json", ".claude/settings.json"] {
        let file = user.path("zebra-home").join(file);
        let text = fs::read_to_string(&file).unwrap();
        let (bark, link) = (
            user.bark().display().to_string(),
            link.display().to_string(),
        );
        assert!(text.contains(&bark), "{text}");
        fs::write(&file, text.replace(&bark, &link)).unwrap();
    }
    holds(
        &user.report(),
        "== bark-claude\n\nServer: starts this bark, by another path\n\
        Hooks: as `bark setup` makes them, by another path\nRule for received files: there\n\n== ",
    );
}

/// A mistake in the settings is shown with the line that has it.
#[test]
fn a_mistake_in_the_settings_does_not_show_them() {
    let user = User::new();
    user.configure("listen = \"zebra.example\"\n");
    let report = user.report();
    assert!(report.contains("expected an address"), "{report}");
    assert!(!report.contains("example"), "{report}");
}

/// bark asks whatever extension lies next to it, in the order of their names. It knows none of them by name.
#[test]
fn each_extension_next_to_bark_says_its_version_and_that_of_its_agent_program() {
    let user = User::with(&[]);
    has(&user.report(), "Extensions: none next to bark");

    user.extension("bark-two", "echo 'agent: not found'");
    let state = "printf 'agent: 4.5.6\\nServer: starts this bark\\nHooks: missing\\n'";
    user.extension("bark-one-more", state);
    let report = user.report();
    let lines = [
        "bark-one-more: 1.2.3 (abc1234)",
        "bark-one-more, agent program: 4.5.6",
        "bark-two: 1.2.3 (abc1234)",
        "bark-two, agent program: not found",
        "System: ",
        "== bark-one-more\n\nServer: starts this bark\nHooks: missing\n\n== Settings",
    ];
    let mut rest = report.as_str();
    for line in lines {
        let at = rest
            .find(line)
            .unwrap_or_else(|| panic!("{line} is not in\n{rest}"));
        rest = &rest[at + line.len()..];
    }
    assert!(!report.contains("Extensions:"), "{report}");
    // One that has nothing more to say gets no part.
    assert!(!report.contains("== bark-two"), "{report}");
    // First which one it is, without a path of the user. Only then the rest, with the bark that asks.
    let asked = [
        "--version".into(),
        format!("--bark {} state", user.bark().display()),
    ];
    assert_eq!(user.calls("bark-one-more"), asked);
    assert_eq!(user.calls("bark-two"), asked);
}

/// The folder is one that others put programs in, and there is a well-known other Bark. Such a program gets the
/// one question that every program knows, and nothing of what it says is kept.
#[test]
fn a_program_with_such_a_name_that_is_not_of_bark_gets_one_question() {
    let user = User::with(&[]);
    // What it prints, with NAME for the name of its file. A name and a number is what most programs say, so the
    // first line alone makes no extension.
    let others = [
        "echo 'Bark Server zebra 2.1.7'",
        "echo 'NAME 0.3.1'",
        "echo 'NAME 1.2.3 (abc1234)'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension one'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension 1 zebra'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension 1.0'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension -1'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension 123456'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'Bark extension 1'",
        "echo 'NAME 1.2.3 (abc1234)'; echo ' bark extension 1'",
        "echo 'NAME 1.2.3 (abc1234)'; echo; echo 'bark extension 1'",
        "echo 'bark extension 1'; echo 'NAME 1.2.3 (abc1234)'",
        "echo 'NAME 1.2.3 (abc1234) bark extension 1'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension 1'; echo zebra",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension 1'; head -c 20000 /dev/zero",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension 1'; echo",
        "echo 'NAME 1.2.3 (abc1234)'; printf 'bark extension 1'",
        "echo 'NAME 1.2.3 (abc1234)'; echo 'bark extension 1'; exit 1",
        // Another number, but the first line is not that of an extension.
        "echo 'NAME zebra'; echo 'bark extension 2'",
        "echo 'NAME 1.2.3 (abc1234) zebra'; echo 'bark extension 1'",
        "echo 'NAME zebra'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3 (zebra)'; echo 'bark extension 1'",
        "echo 'NAMEe 1.2.3'; echo 'bark extension 1'",
        "echo 'NAME  1.2.3'; echo 'bark extension 1'",
        "echo 'NAME 1..3'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3 (abc1234-zebra)'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3-Zebra'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3- (abc1234)'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3 ()'; echo 'bark extension 1'",
        // The address of a machine is no version, also not where a word may stand.
        "echo 'NAME 192.0.2.77'; echo 'bark extension 1'",
        "echo 'NAME 1.2-192.0.2.77'; echo 'bark extension 1'",
        "echo 'NAME 1'; echo 'bark extension 1'",
        "echo 'NAME 123456.1'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3-abcdefghijklmnopqrstu'; echo 'bark extension 1'",
        // A commit is 7 to 40 digits and letters to f.
        "echo 'NAME 1.2.3 (abc123)'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3 (abcdef0123abcdef0123abcdef0123abcdef01234)'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3 (abc1234-dirty-dirty)'; echo 'bark extension 1'",
        "echo 'NAME 1.2.3 (-dirty)'; echo 'bark extension 1'",
        "true",
    ];
    // Names of words that bark knows, so that the report tells them apart.
    let words = include_str!("../src/known_words.txt").lines();
    let words: Vec<_> = words
        .filter(|word| word.len() > 3 && word.bytes().all(|it| it.is_ascii_lowercase()))
        .collect();
    let name = |at: usize| match at {
        0 => "bark-server".to_owned(),
        at => format!("bark-a-{}", words[at]),
    };
    for (at, says) in others.iter().enumerate() {
        user.beside(&name(at), &says.replace("NAME", &name(at)));
    }
    // Their names do not even say that they could be one, so they are not started.
    let unnamed = [
        "bark-One",
        "bark-",
        "bark-a_b",
        "bark-a--b",
        "barks",
        "bark-é",
    ];
    for name in unnamed {
        user.beside(name, "echo zebra");
    }
    fs::create_dir(user.programs.path().join("bark-folder")).unwrap();
    fs::write(
        user.programs.path().join("bark-file"),
        "#!/bin/sh\necho zebra\n",
    )
    .unwrap();
    // These are extensions. Without a commit: so says one that was built by hand. From changed files, as
    // `make install` says it. Before a release, with a word that bark knows and with one that it does not.
    let extension = |name: &str, version: &str| {
        let says = format!(
            "[ \"$1\" != --version ] || {{ echo '{name} {version}'; echo 'bark extension 1'; }}"
        );
        user.beside(name, &says);
    };
    extension("bark-plain", "0.2.0");
    extension("bark-old", "0.2.0 (abc1234-dirty)");
    extension(
        "bark-next",
        "0.3.0-rc.1 (abcdef0123abcdef0123abcdef0123abcdef0123)",
    );
    extension("bark-more", "0.3.0-zebra.1 (abc1234)");
    // One for a bark that expects something else of it. Which one it is, is still said.
    let another = "echo 'bark-other 0.9.0 (abc1234)'; echo 'bark extension 2'";
    user.beside("bark-other", another);
    user.beside(
        "bark-none",
        "echo 'bark-none 0.1.0'; echo 'bark extension 0'",
    );

    let report = user.report();
    for (at, says) in others.iter().enumerate() {
        let name = name(at);
        has(&report, &format!("{name}: not an extension of bark"));
        assert_eq!(user.calls(&name), ["--version"], "{says}");
    }
    has(&report, "bark-plain: 0.2.0");
    has(&report, "bark-old: 0.2.0 (abc1234-dirty)");
    has(
        &report,
        "bark-next: 0.3.0-rc.1 (abcdef0123abcdef0123abcdef0123abcdef0123)",
    );
    has(&report, "bark-more: 0.3.0-*** (abc1234)");
    has(
        &report,
        "bark-other: 0.9.0 (abc1234), made for another bark",
    );
    has(&report, "bark-none: 0.1.0, made for another bark");
    for name in ["bark-other", "bark-none"] {
        assert_eq!(user.calls(name), ["--version"], "{name}");
    }
    assert!(!report.contains("== bark-"), "{report}");
    for name in unnamed.iter().chain(&["bark-folder", "bark-file"]) {
        assert!(!report.contains(&format!("{name}:")), "{name}: {report}");
        assert_eq!(user.calls(name), [""; 0], "{name}");
    }
}

/// The name of a file may be that of a person or of a customer. It is shown as far as bark knows its words, as
/// all else, whether the program is an extension or not.
#[test]
fn the_name_of_a_file_is_shown_only_as_far_as_bark_knows_it() {
    let user = User::with(&[]);
    user.extension(
        "bark-zebra-desk",
        "echo 'agent: 4.5.6'; echo 'Server: missing'",
    );
    let report = user.report();
    holds(
        &report,
        "\nbark-***: 1.2.3 (abc1234)\nbark-***, agent program: 4.5.6\nSystem: ",
    );
    holds(&report, "\n== bark-***\n\nServer: missing\n");
    fs::remove_file(user.programs.path().join("bark-zebra-desk")).unwrap();

    user.beside("bark-acme-zebra", "echo 'bark-acme-zebra 0.3.1'");
    has(&user.report(), "bark-***: not an extension of bark");
    fs::remove_file(user.programs.path().join("bark-acme-zebra")).unwrap();

    // A number may be an address, a telephone or a birthday. No part of a name is shown for being one.
    let numbered = [
        "bark-192-0-2-77",
        "bark-34-600-123-456",
        "bark-zen-24-12-1980",
        "bark-one-1",
        "bark-7",
    ];
    for name in numbered {
        user.extension(name, "echo 'agent: 4.5.6'; echo 'Server: missing'");
    }
    user.extension(
        "bark-one-more",
        "echo 'agent: 4.5.6'; echo 'Server: missing'",
    );
    let report = user.report();
    for part in [
        "192",
        "77",
        "600",
        "456",
        "1980",
        "bark-one-1",
        "bark-7",
        "bark-zen",
    ] {
        assert!(!report.contains(part), "{part} is in\n{report}");
    }
    let shown = |line: &str| report.lines().filter(|its| *its == line).count();
    assert_eq!(
        shown("bark-***: 1.2.3 (abc1234)"),
        numbered.len(),
        "{report}"
    );
    assert_eq!(shown("== bark-***"), numbered.len(), "{report}");
    has(&report, "bark-one-more: 1.2.3 (abc1234)");
    has(&report, "== bark-one-more");
    for name in numbered.iter().chain(&["bark-one-more"]) {
        fs::remove_file(user.programs.path().join(name)).unwrap();
    }

    user.beside("bark-zebra", "exec sleep 60");
    let ran = user.run();
    let report = fs::read_dir(user.path("here")).unwrap().next().unwrap();
    let report = fs::read_to_string(report.unwrap().path()).unwrap();
    has(&report, "bark-***: does not answer");
    // Whoever waits sits at this machine, and is told the name as it is.
    let told = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(told, "bark: waiting for bark-zebra\n");
}

/// Whoever may write the file decides what it does. The group may: where each user has a group of their own,
/// all that they build is open to it.
#[test]
fn a_file_that_everybody_can_write_is_not_started() {
    let user = User::with(&[]);
    let modes = [
        ("bark-all", 0o757),
        ("bark-open", 0o777),
        ("bark-same", 0o775),
        ("bark-plain", 0o755),
    ];
    for (name, mode) in modes {
        let program = user.extension(name, "echo 'agent: 4.5.6'");
        fs::set_permissions(program, fs::Permissions::from_mode(mode)).unwrap();
    }
    let report = user.report();
    for name in ["bark-all", "bark-open"] {
        let line = format!("{name}: everybody can write this file, so it was not started");
        has(&report, &line);
        assert_eq!(user.calls(name), [""; 0]);
    }
    has(&report, "bark-same, agent program: 4.5.6");
    has(&report, "bark-plain, agent program: 4.5.6");
}

/// What it says goes to people who do not know this machine, and they read it on a terminal.
#[test]
fn what_an_extension_says_is_shown_only_as_far_as_bark_knows_it() {
    let user = User::with(&[]);
    for (state, agent) in [
        ("echo 'agent: 2.1.7'", "2.1.7"),
        ("echo 'agent: 0.181.0-alpha.3'", "0.181.0-alpha.3"),
        ("echo 'agent: 0.181.0-zebra.3'", "0.181.0-***"),
        // Whatever the extension took for a version: bark looks at it again.
        ("echo 'agent: zebra'", "not a version"),
        ("echo 'agent: 2.1.7 zebra'", "not a version"),
        ("echo 'agent: 192.0.2.77'", "not a version"),
        ("echo 'agent: 1.2-192.0.2.77'", "not a version"),
        ("echo 'agent: 2.1.7 (abc1234)'", "not a version"),
        ("echo 'agent: '", "not a version"),
        ("echo 'agent: does not answer'", "does not answer"),
        ("echo 'agent: not found'", "not found"),
        ("echo 'agent: does not start'", "does not start"),
        ("echo 'agent: says nothing'", "says nothing"),
        ("echo 'Server: missing'", "says nothing"),
        ("true", "says nothing"),
        (
            "echo 'Server: missing'; echo 'agent: 2.1.7'",
            "says nothing",
        ),
        ("echo 'agent: 2.1.7'; exit 3", "not said"),
    ] {
        user.extension("bark-one", state);
        let line = format!("bark-one, agent program: {agent}");
        has(&user.report(), &line);
        fs::remove_file(user.programs.path().join("bark-one")).unwrap();
    }
    user.extension("bark-fails", "echo 'agent: 2.1.7'; echo zebra; exit 3");
    holds(&user.report(), "== bark-fails\n\n`state` failed.\n");
    fs::remove_file(user.programs.path().join("bark-fails")).unwrap();

    let state = "echo 'agent: 2.1.7'\n\
        printf 'Server: \\033[2Kmiss\\342\\200\\256ing\\n'\n\
        echo 'Hooks: zebra-desk /home/zebra 192.0.2.7'\n\
        yes missing | head -100 | tr '\\n' ' '; echo\n\
        printf 'Server: \\342\\200\\256 missing \\342\\200\\217\\n'\n\
        i=0; while [ $i -lt 300 ]; do echo \"Server: missing\"; i=$((i+1)); done";
    user.extension("bark-long", state);
    let report = user.report();
    has(&report, "bark-long, agent program: 2.1.7");
    let part = report.split("== bark-long\n\n").nth(1).unwrap();
    let part: Vec<_> = part.split("\n\n== ").next().unwrap().lines().collect();
    // Neither the escape code nor the sign that turns the text around. What is left of them is no word.
    assert_eq!(part[0], "Server: [***");
    assert_eq!(part[1], "Hooks: *** *** address-1", "{report}");
    // 200 characters of it.
    assert_eq!(part[2], ["missing"; 25].join(" "));
    // Such a sign alone is dropped too, and is not a word that would be hidden.
    assert_eq!(part[3], "Server: missing");
    assert_eq!(part.len(), 21, "{part:#?}");
    assert_eq!(part[20], "… (284 more lines)");
    assert!(!report.contains('\u{1b}') && !report.contains('\u{202e}'));
}

/// What is given to bark is not passed on: an extension, and what it asks, may read until the end.
#[test]
fn an_extension_gets_no_input() {
    let user = User::with(&[]);
    let does = "case \"$*\" in\n\
        --version) cat > \"$0.first\"; echo 'bark-one 1.2.3'; echo 'bark extension 1' ;;\n\
        *) cat > \"$0.second\"; echo 'agent: 4.5.6' ;;\nesac";
    let program = user.beside("bark-one", does);
    let mut command = user.command(&user.bark());
    command.arg("report").stdin(Stdio::piped());
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut bark = command.spawn().unwrap();
    bark.stdin.take().unwrap().write_all(b"zebra\n").unwrap();
    let ran = process::output(bark);
    assert!(ran.status.success(), "{ran:?}");
    for asked in ["first", "second"] {
        let got = fs::read(format!("{}.{asked}", program.display())).unwrap();
        assert_eq!(got, b"", "{asked}");
    }
}

/// Twenty lines are shown, but an extension may print without end. Only 16 KiB of it are read: the lines after
/// that are not even counted.
#[test]
fn only_so_much_of_what_an_extension_says_is_kept() {
    let user = User::with(&[]);
    user.extension("bark-long", "echo 'agent: 4.5.6'; yes missing | head -5000");
    let report = user.report();
    // 13 bytes for the first line, then 8 for each. The start of one more is not a line.
    let lines = (16 * 1024 - 13) / 8;
    // There were more than these, and the report says that it does not know how many.
    holds(
        &report,
        &format!("\n… ({} more lines, cut after 16 KiB)\n", lines - 20),
    );
    // The line that was cut is not shown as if the extension had said it so.
    let filled = "x".repeat(16 * 1024 - 13 - 1 - "Server: starts".len());
    let state = format!("echo 'agent: 4.5.6'; echo {filled}; echo 'Server: starts another bark'");
    user.extension("bark-long", &state);
    let report = user.report();
    holds(
        &report,
        "== bark-long\n\n***\n… (cut after 16 KiB)\n\n== Settings",
    );
    // An answer that ends where bark stops reading is whole.
    let filled = "x".repeat(16 * 1024 - 13 - 1);
    let state = format!("echo 'agent: 4.5.6'; echo {filled}");
    user.extension("bark-long", &state);
    let report = user.report();
    holds(&report, "== bark-long\n\n***\n\n== Settings");
    // And more lines than are shown, all of them read, are counted to the last.
    user.extension("bark-long", "echo 'agent: 4.5.6'; yes missing | head -25");
    let report = user.report();
    holds(&report, "\n… (5 more lines)\n");
}

/// bark waits 10 seconds for `state`, and the page for extensions says so. An extension whose agent program
/// is slow may need most of them.
#[test]
fn an_extension_that_answers_late_but_in_time_is_heard() {
    let user = User::with(&[]);
    let state = "sleep 7; echo 'agent: 4.5.6'; echo 'Server: starts this bark'";
    user.extension("bark-slow", state);
    let started = std::time::Instant::now();
    let report = user.report();
    let took = started.elapsed();
    has(&report, "bark-slow, agent program: 4.5.6");
    holds(&report, "== bark-slow\n\nServer: starts this bark\n");
    assert!(took >= std::time::Duration::from_secs(7), "{took:?}");
}

#[test]
fn an_extension_that_hangs_holds_up_nothing() {
    let user = User::with(&[]);
    user.beside("bark-slow", "exec sleep 60");
    let ran = user.run();
    let report = fs::read_dir(user.path("here")).unwrap().next().unwrap();
    let report = fs::read_to_string(report.unwrap().path()).unwrap();
    has(&report, "bark-slow: does not answer");
    assert_eq!(user.calls("bark-slow"), ["--version"]);
    // Whoever waits for the report is told for what.
    let told = String::from_utf8(ran.stderr).unwrap();
    assert_eq!(told, "bark: waiting for bark-slow\n");
}

/// Its children go with it, also one that holds its output open.
#[test]
fn an_extension_that_hangs_later_leaves_no_process_behind() {
    let user = User::with(&[]);
    let note = user.path("child");
    let state = format!("sleep 61 & echo $! > {}; wait", note.display());
    user.extension("bark-slow", &state);
    let report = user.report();
    holds(
        &report,
        "bark-slow: 1.2.3 (abc1234)\nbark-slow, agent program: not said\n",
    );
    holds(&report, "== bark-slow\n\n`state` does not answer.\n");
    let child = fs::read_to_string(&note).unwrap().trim().parse().unwrap();
    let child = rustix::process::Pid::from_raw(child).unwrap();
    bark_testkit::wait::poll_until("the child is gone", || {
        rustix::process::test_kill_process(child).is_err()
    });
}

/// The extension for Codex as Cargo built it, with a `codex` of the test: bark knows every word of its sentences,
/// so none of them is hidden.
#[test]
fn what_the_extension_for_codex_says_is_shown_in_full() {
    let user = User::with(&["codex"]);
    let report = user.report();
    has(&report, "bark-codex, agent program: not found");
    assert!(!report.contains("== bark-codex"), "{report}");

    let bark = user.bark();
    let link = user.path("link/bark");
    fs::create_dir(user.path("link")).unwrap();
    std::os::unix::fs::symlink(&bark, &link).unwrap();
    let server = |command: &str, enabled: bool| {
        format!(
            "cat <<'END'\n{{\"enabled\":{enabled},\"transport\":{{\"type\":\"stdio\",\"command\":\"{command}\",\
            \"args\":[\"mcp\"],\"env\":{{\"TOKEN\":\"zebra\"}}}}}}\nEND"
        )
    };
    for (does, stands) in [
        (
            "echo \"Error: No MCP server named 'bark' found.\" >&2; exit 1".to_owned(),
            "missing",
        ),
        (server(bark.to_str().unwrap(), true), "starts this bark"),
        // By a link to it too.
        (
            server(link.to_str().unwrap(), true),
            "starts this bark, by another path",
        ),
        (
            server(link.to_str().unwrap(), false),
            "starts this bark, by another path, turned off",
        ),
        (
            server(bark.to_str().unwrap(), false),
            "starts this bark, turned off",
        ),
        (
            server("/home/zebra/bark", true),
            "starts another bark than this one",
        ),
        (
            server("/home/zebra/other", true),
            "another server has the name",
        ),
        ("echo zebra".to_owned(), "not understood"),
        ("exec sleep 60".to_owned(), "Codex fails"),
    ] {
        let does = format!(
            "#!/bin/sh\ncase \"$1\" in\n--version) echo 'codex-cli 0.180.0' ;;\nmcp)\n{does}\n;;\nesac\n"
        );
        process::write_program(&user.path("bin/codex"), &does);
        let report = user.report();
        has(&report, "bark-codex, agent program: 0.180.0");
        holds(
            &report,
            &format!("== bark-codex\n\nServer: {stands}\nWaking: off\n\n== "),
        );
    }
}

/// The same for the line about waking when that is on.
#[test]
fn how_waking_stands_in_antigravity_is_shown_in_full() {
    let user = User::with(&["agy"]);
    process::write_program(&user.path("bin/agy"), "#!/bin/sh\necho 1.6.4\n");
    let folder = user.path("zebra-home/.gemini/config");
    fs::create_dir_all(&folder).unwrap();
    let windows = user.path("zebra-windows/agy");
    let mut makes = fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut makes, 0o700);
    makes.recursive(true).create(&windows).unwrap();
    let shows = |waking: &str| {
        let line =
            format!("Hook: missing\nWaking: {waking}\nRule for received files: missing\n\n== ");
        holds(&user.report(), &line);
    };
    let on = format!("wake = true\nwindows = \"{}\"\n", windows.display());
    fs::write(folder.join("bark.toml"), on).unwrap();
    shows("on");
    let window = bark_node::Process::with(std::process::id().try_into().unwrap()).unwrap();
    let file = windows.join(format!("{}-{}", window.pid, window.started));
    fs::write(
        file,
        r#"{"conversation":"zebra","asked":false,"refused":3,"server":null}"#,
    )
    .unwrap();
    shows("on, but a session does not take the line");
    fs::write(folder.join("bark.toml"), "wake = \"zebra\"\n").unwrap();
    shows("not understood");
}

/// The extension for Antigravity as Cargo built it, with an `agy` and the files of the test: bark knows its name
/// and every word of its sentences, so nothing of them is hidden.
#[test]
fn what_the_extension_for_antigravity_says_is_shown_in_full() {
    let user = User::with(&["agy"]);
    let report = user.report();
    has(&report, "bark-agy, agent program: not found");
    assert!(!report.contains("== bark-agy"), "{report}");

    process::write_program(&user.path("bin/agy"), "#!/bin/sh\necho 1.6.4\n");
    let folder = user.path("zebra-home/.gemini/config");
    fs::create_dir_all(&folder).unwrap();
    let bark = user.bark();
    let own = bark.with_file_name("bark-agy");
    let server = |command: &str, off: bool| {
        json!({"mcpServers": {"bark": {
            "command": command, "args": ["mcp"], "disabled": off, "env": {"TOKEN": "zebra"},
        }}})
        .to_string()
    };
    let hook = |program: &str, on: bool| {
        let command = format!("exec {program} hook");
        let hook = json!({"type": "command", "command": command, "timeout": 5});
        json!({"bark": {"enabled": on, "PreInvocation": [hook]}}).to_string()
    };
    let link = |program: &str| {
        let link = user.path("zebra-home").join(program);
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(bark.with_file_name(program), &link).unwrap();
        link.to_str().unwrap().to_owned()
    };
    let (this, own) = (bark.to_str().unwrap(), own.to_str().unwrap());
    for (servers, server_stands, hooks, hook_stands) in [
        ("{}".to_owned(), "missing", "{}".to_owned(), "missing"),
        (
            server(this, false),
            "starts this bark",
            hook(own, true),
            "as `bark setup agy` makes it",
        ),
        (
            server(this, true),
            "starts this bark, turned off",
            hook(own, false),
            "as `bark setup agy` makes it, turned off",
        ),
        (
            server(&link("bark"), false),
            "starts this bark, by another path",
            hook(&link("bark-agy"), false),
            "as `bark setup agy` makes it, by another path, turned off",
        ),
        (
            server("/home/zebra/bark", false),
            "starts another bark than this one",
            hook("/home/zebra/bark-agy", true),
            "not as `bark setup agy` makes it",
        ),
        (
            server(this, false),
            "starts this bark",
            hook("/home/zebra/bark-agy", false),
            "not as `bark setup agy` makes it, turned off",
        ),
        (
            server("/home/zebra/other", false),
            "another server has the name",
            hook("/home/zebra/other", true),
            "another hook has the name",
        ),
        (
            "zebra".to_owned(),
            "not understood",
            "zebra".to_owned(),
            "not understood",
        ),
        (
            " ".repeat(4 * 1024 * 1024 + 1),
            "not looked at, the file is too long",
            " ".repeat(4 * 1024 * 1024 + 1),
            "not looked at, the file is too long",
        ),
    ] {
        fs::write(folder.join("mcp_config.json"), servers).unwrap();
        fs::write(folder.join("hooks.json"), hooks).unwrap();
        let report = user.report();
        has(&report, "bark-agy, agent program: 1.6.4");
        holds(
            &report,
            &format!(
                "== bark-agy\n\nServer: {server_stands}\nHook: {hook_stands}\nWaking: off\nRule for received files: \
                missing\n\n== "
            ),
        );
    }

    // Without a home there are no settings to look for, and it has a sentence for that.
    let report = user.report_of(user.command(&user.bark()).env_remove("HOME").arg("report"));
    has(&report, "bark-agy, agent program: 1.6.4");
    holds(&report, "== bark-agy\n\nSettings: not found\n\n== ");
}

/// The extension for pi as Cargo built it, with a `pi` and the files of the test: bark knows its name and every word
/// of its sentences, so nothing of them is hidden.
#[test]
fn what_the_extension_for_pi_says_is_shown_in_full() {
    let user = User::with(&["pi"]);
    let report = user.report();
    has(&report, "bark-pi, agent program: not found");
    assert!(!report.contains("== bark-pi"), "{report}");

    process::write_program(&user.path("bin/pi"), "#!/bin/sh\necho 1.11.0\n");
    let folder = user.path("zebra-home/.pi/agent");
    fs::create_dir_all(folder.join("extensions")).unwrap();
    let bark = user.bark();
    let link = user.path("zebra-home/bark");
    std::os::unix::fs::symlink(&bark, &link).unwrap();
    let script = |bark: &str| {
        include_str!("../../../extensions/bark-pi/src/bark.js").replace("/the/path/of/bark", bark)
    };
    let server = |command: &str, on: bool| {
        let entry =
            json!({"command": command, "args": ["mcp"], "enabled": on, "env": {"TOKEN": "zebra"}});
        json!({"mcpServers": {"bark": entry}}).to_string()
    };
    let (this, link) = (bark.to_str().unwrap(), link.to_str().unwrap());
    // Whether it wakes, in the first of them.
    let switches = [
        ("wake = true\n", "on"),
        ("wake = false\n", "off"),
        ("zebra", "not understood"),
    ];
    let mut switches = switches.into_iter();
    let mut waking = "off";
    for (file, file_stands, servers, server_stands) in [
        (script(this), "starts this bark", "{}".to_owned(), "none"),
        (
            script(link),
            "starts this bark, by another path",
            server(this, true),
            "starts this bark",
        ),
        (
            script("/home/zebra/bark"),
            "starts another bark than this one",
            server(this, false),
            "starts this bark, turned off",
        ),
        (
            "zebra".to_owned(),
            "another file has the name",
            server(link, false),
            "starts this bark, by another path, turned off",
        ),
        (
            script(this),
            "starts this bark",
            server("/home/zebra/bark", true),
            "starts another bark than this one",
        ),
        (
            script(this),
            "starts this bark",
            server("/home/zebra/other", true),
            "another server has the name",
        ),
        (
            script(this),
            "starts this bark",
            "zebra".to_owned(),
            "not understood",
        ),
        (
            script(this),
            "starts this bark",
            " ".repeat(4 * 1024 * 1024 + 1),
            "not looked at, the file is too long",
        ),
    ] {
        fs::write(folder.join("extensions/bark.js"), file).unwrap();
        fs::write(folder.join("mcp.json"), servers).unwrap();
        if let Some((switch, stands)) = switches.next() {
            fs::write(folder.join("bark.toml"), switch).unwrap();
            waking = stands;
        }
        let report = user.report();
        has(&report, "bark-pi, agent program: 1.11.0");
        holds(
            &report,
            &format!(
                "== bark-pi\n\nFile: {file_stands}\nServer in the settings: {server_stands}\nWaking: {waking}\n\n== "
            ),
        );
    }
    // What keeps pi from the file, with it and without it.
    let off = r#"{"extensions": ["-extensions/bark.js"]}"#;
    for (name, text, how) in [
        ("settings.json", off, "turned off in the settings"),
        ("settings.json", "zebra", "and the settings may turn it off"),
        (
            "extensions/index.ts",
            "",
            "and pi takes another file in its place",
        ),
        (
            "extensions/package.json",
            "zebra",
            "and pi may take another file in its place",
        ),
        (
            "extensions/.gitignore",
            "*",
            "and another file there turns it off",
        ),
        (
            "extensions/.gitignore",
            "z[e]bra",
            "and another file there may turn it off",
        ),
    ] {
        let path = folder.join(name);
        fs::write(&path, text).unwrap();
        for (is_there, stands) in [(true, "starts this bark"), (false, "missing")] {
            match is_there {
                true => fs::write(folder.join("extensions/bark.js"), script(this)).unwrap(),
                false => fs::remove_file(folder.join("extensions/bark.js")).unwrap(),
            }
            let report = user.report();
            holds(&report, &format!("== bark-pi\n\nFile: {stands}, {how}\n"));
        }
        fs::remove_file(path).unwrap();
    }
    let report = user.report();
    holds(&report, "== bark-pi\n\nFile: missing\n");
    let report = user.report_of(user.command(&user.bark()).env_remove("HOME").arg("report"));
    holds(&report, "== bark-pi\n\nSettings: not found\n\n== ");

    // The sentences for what the test cannot well make: a stand-in says them.
    let user = User::with(&[]);
    let said = "File: starts this bark, with an older text\nFile: cannot be read\n";
    user.beside(
        "bark-pi",
        &with_any_bark(&format!("printf 'agent: 1.11.0\n{said}'")),
    );
    holds(&user.report(), &format!("== bark-pi\n\n{said}"));
}

/// The same for OpenCode.
#[test]
fn what_the_extension_for_opencode_says_is_shown_in_full() {
    let user = User::with(&["opencode"]);
    let report = user.report();
    has(&report, "bark-opencode, agent program: not found");
    assert!(!report.contains("== bark-opencode"), "{report}");

    process::write_program(
        &user.path("bin/opencode"),
        "#!/bin/sh\necho opencode v2.6.7\n",
    );
    let folder = user.path("zebra-home/.config/opencode");
    fs::create_dir_all(folder.join("plugins/bark")).unwrap();
    let bark = user.bark();
    let link = user.path("zebra-home/bark");
    std::os::unix::fs::symlink(&bark, &link).unwrap();
    let script = |bark: &str| {
        include_str!("../../../extensions/bark-opencode/src/server.js")
            .replace("/the/path/of/bark", bark)
    };
    let window = include_str!("../../../extensions/bark-opencode/src/tui.js").to_owned();
    let server = |command: &str, off: bool| {
        let entry = json!({"command": [command, "mcp"], "disabled": off, "environment": {"TOKEN": "zebra"}});
        json!({"mcp": {"servers": {"bark": entry}}}).to_string()
    };
    let (this, link) = (bark.to_str().unwrap(), link.to_str().unwrap());
    for (service, service_stands, windows, windows_stand, servers, server_stands) in [
        (
            script(this),
            "starts this bark",
            window.clone(),
            "is there",
            "{}".to_owned(),
            "none",
        ),
        (
            script(link),
            "starts this bark, by another path",
            "zebra".into(),
            "another file has the name",
            server(this, false),
            "starts this bark",
        ),
        (
            script("/home/zebra/bark"),
            "starts another bark than this one",
            window.clone(),
            "is there",
            server(this, true),
            "starts this bark, turned off",
        ),
        (
            script(this),
            "starts this bark, turned off in the settings",
            window.clone(),
            "is there",
            r#"{"plugins": ["-bark"], "mcp": {"bark": 7}}"#.into(),
            "another server has the name",
        ),
        (
            script(this),
            "starts this bark, and the settings may turn it off",
            window.clone(),
            "is there",
            "zebra".into(),
            "not understood",
        ),
    ] {
        fs::write(folder.join("plugins/bark/server.js"), service).unwrap();
        fs::write(folder.join("plugins/bark/tui.js"), windows).unwrap();
        fs::write(folder.join("opencode.json"), servers).unwrap();
        let report = user.report();
        has(&report, "bark-opencode, agent program: 2.6.7");
        holds(
            &report,
            &format!(
                "== bark-opencode\n\nFile for the service: {service_stands}\nFile for the windows: {windows_stand}\n\
                Server in the settings: {server_stands}\nWaking: off\n\n== "
            ),
        );
    }
    fs::remove_dir_all(folder.join("plugins")).unwrap();
    let report = user.report();
    holds(&report, "\nFile for the windows: missing\n");
}

/// The same for Hermes.
#[test]
fn what_the_extension_for_hermes_says_is_shown_in_full() {
    let user = User::with(&["hermes"]);
    let report = user.report();
    has(&report, "bark-hermes, agent program: not found");
    assert!(!report.contains("== bark-hermes"), "{report}");

    let hermes = "#!/bin/sh\necho 'Hermes Agent v1.0.8+2146.g73cd2be (2026.9.24) · stable'\n";
    process::write_program(&user.path("bin/hermes"), hermes);
    let folder = user.path("zebra-home/.hermes/plugins/bark");
    let stands = |code: &str, about: &str| {
        let report = user.report();
        has(&report, "bark-hermes, agent program: 1.0.8");
        let expected = format!(
            "== bark-hermes\n\nFile of the plugin: {code}\nFile about the plugin: {about}\nSettings: not looked at\nWaking: \
            off\n\n== "
        );
        holds(&report, &expected);
    };
    stands("missing", "missing");
    fs::create_dir_all(&folder).unwrap();
    let bark = user.bark();
    let link = user.path("zebra-home/bark");
    std::os::unix::fs::symlink(&bark, &link).unwrap();
    let about = include_str!("../../../extensions/bark-hermes/src/plugin/plugin.yaml");
    for (bark, starts) in [
        (bark.to_str().unwrap(), "starts this bark"),
        (link.to_str().unwrap(), "starts this bark, by another path"),
        ("/home/zebra/bark", "starts another bark than this one"),
    ] {
        let code = include_str!("../../../extensions/bark-hermes/src/plugin/__init__.py");
        fs::write(
            folder.join("__init__.py"),
            code.replace("/the/path/of/bark", bark),
        )
        .unwrap();
        fs::write(folder.join("plugin.yaml"), about).unwrap();
        stands(starts, "is there");
    }
    fs::write(folder.join("plugin.yaml"), "zebra").unwrap();
    stands(
        "starts another bark than this one",
        "another file has the name",
    );
}

/// On a Mac, bark is started through a link, and its extensions lie next to the real file. bark is named by the
/// link there, and on Linux by the real file: so only a Mac shows whether it looks in both places.
#[test]
fn through_a_link_it_finds_the_extensions_next_to_the_real_bark() {
    let user = User::with(&[]);
    let link = user.path("bin/bark");
    std::os::unix::fs::symlink(user.bark(), &link).unwrap();
    user.beside("bark-one", &with_any_bark("echo 'agent: 4.5.6'"));
    let ran = user.run_as(&link);
    assert!(ran.status.success(), "{ran:?}");
    let report = fs::read_dir(user.path("here")).unwrap().next().unwrap();
    let report = fs::read_to_string(report.unwrap().path()).unwrap();
    has(&report, "bark-one, agent program: 4.5.6");
    // The bark that it names is the one that was started, by either name.
    let asked = user.calls("bark-one");
    let named = [&link, &user.bark()].map(|bark| format!("--bark {} state", bark.display()));
    assert!(named.contains(&asked[1]), "{asked:?}");
}

/// What an extension does, whatever bark names itself.
fn with_any_bark(state: &str) -> String {
    format!(
        "case \"$1 $3\" in\n'--version '*) echo \"$(basename \"$0\") 1.2.3\"; echo 'bark extension 1' ;;\n\
        '--bark state') {state} ;;\n*) exit 9 ;;\nesac"
    )
}

/// Beside the link lies a file of that name which is no program. The extension next to the real bark is the one.
#[test]
fn a_file_beside_the_link_that_cannot_be_run_does_not_hide_the_extension() {
    let user = User::with(&[]);
    user.beside("bark-one", &with_any_bark("echo 'agent: 4.5.6'"));
    let link = user.path("bin/bark");
    std::os::unix::fs::symlink(user.bark(), &link).unwrap();
    fs::write(user.path("bin/bark-one"), "notes\n").unwrap();
    let ran = user.run_as(&link);
    assert!(ran.status.success(), "{ran:?}");
    let report = fs::read_dir(user.path("here")).unwrap().next().unwrap();
    let report = fs::read_to_string(report.unwrap().path()).unwrap();
    has(&report, "bark-one, agent program: 4.5.6");
}

/// Where bark crashed stays in it. What only looks like that does not.
#[test]
fn only_places_in_bark_are_shown() {
    let user = User::new();
    let crates = bark_testkit::repository().join("crates");
    let mut places = vec!["crates/bark/src/mcp/tools.rs:12:5".to_owned()];
    for name in [
        "bark",
        "bark-client",
        "bark-files",
        "bark-proto",
        "bark-store",
        "bark-link",
        "bark-node",
    ] {
        for file in fs::read_dir(crates.join(name).join("src")).unwrap() {
            let file = file.unwrap().file_name().into_string().unwrap();
            if file.ends_with(".rs") {
                places.push(format!("crates/{name}/src/{file}:12:5"));
            }
        }
    }
    let log = user.place.folders.log();
    fs::write(&log, places.join("\n") + "\n").unwrap();
    let report = user.report();
    for place in &places {
        has(&report, place);
    }
    for other in [
        "crates/bark-zebra/src/node.rs:12:5",
        "crates/barkzebra.rs:1",
        "crates/bark/home/zebra/notes.rs",
        "crates/bark-node/src/zebra.rs:12:5",
        "crates/bark-node/src/zebra/node.rs:12:5",
        "crates/bark-node/src/node.rs:zebra",
    ] {
        fs::write(&log, format!("{other}\n")).unwrap();
        has(&user.report(), "***");
    }
}

#[test]
fn it_says_that_the_log_is_empty() {
    let user = User::new();
    fs::write(user.place.folders.log(), "").unwrap();
    has(&user.report(), "It is empty.");
}

#[test]
fn it_says_where_it_cannot_write() {
    let user = User::new();
    let here = user.path("here");
    fs::set_permissions(&here, fs::Permissions::from_mode(0o500)).unwrap();
    let ran = user.run();
    assert_eq!(ran.status.code(), Some(1));
    let said = String::from_utf8(ran.stderr).unwrap();
    // On a Mac the folder for temporary files is behind a link.
    let real = here.canonicalize().unwrap();
    let expected = format!("cannot write the report in {}: ", real.display());
    assert!(said.contains(&expected), "{said}");

    // The folder has the name that somebody gave it.
    let odd = user.path("odd\u{1b}[2J");
    fs::create_dir(&odd).unwrap();
    fs::set_permissions(&odd, fs::Permissions::from_mode(0o500)).unwrap();
    let mut command = user.command(&user.bark());
    let ran = process::run(command.arg("report").current_dir(&odd));
    let said = String::from_utf8(ran.stderr).unwrap();
    assert!(said.contains(r"/odd\u{1b}[2J': "), "{said:?}");
}

/// Only the user may read it, and an older one stays.
#[test]
fn each_report_is_a_file_of_its_own() {
    let user = User::new();
    for _ in 0..2 {
        assert!(user.run().status.success());
    }
    let files: Vec<_> = fs::read_dir(user.path("here")).unwrap().flatten().collect();
    assert_eq!(files.len(), 2);
    for file in files {
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
}

/// Otherwise a new error text would be all stars.
#[test]
fn it_knows_the_words_of_all_errors_of_bark() {
    let crates = bark_testkit::repository().join("crates");
    let mut texts = Vec::new();
    for name in [
        "bark-client",
        "bark-files",
        "bark-proto",
        "bark-store",
        "bark-link",
        "bark-node",
    ] {
        for file in fs::read_dir(crates.join(name).join("src")).unwrap() {
            let source = fs::read_to_string(file.unwrap().path()).unwrap();
            for text in source.split("#[error(\"").skip(1) {
                texts.push(text.split('"').next().unwrap().to_owned());
            }
        }
    }
    assert!(texts.len() > 40);
    let user = User::new();
    let mut log = String::new();
    for text in &texts {
        // Without what is filled in.
        let fixed: Vec<_> = text
            .split('{')
            .map(|part| part.rsplit('}').next().unwrap())
            .collect();
        log += &(fixed.join(" ") + "\n");
    }
    fs::write(user.place.folders.log(), &log).unwrap();
    let report = user.report();
    let unknown: Vec<_> = report
        .lines()
        .filter(|line| line.contains("***") && !line.contains("stands for"))
        .collect();
    assert!(
        unknown.is_empty(),
        "add their words to known_words.txt: {unknown:#?}"
    );
}
