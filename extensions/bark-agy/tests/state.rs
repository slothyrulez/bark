//! `bark-agy state`, which bark asks for a bug report: the version of Antigravity first, then how bark's server
//! and its hook stand there, in sentences of its own. With an `agy` and a home of its own.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use bark_client::{ASK_SLACK, STATE_PATIENCE, STATE_READS};
use bark_testkit::process::{copy_program, run, write_program};
use serde_json::{Value, json};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bark-agy");

/// What nothing may repeat: it stands where a token, a name or a path of the user would stand.
const SECRET: &str = "SECRETWORD";

struct User {
    root: TempDir,
}

impl User {
    /// With this program next to a bark, and no `agy` yet.
    fn new() -> Self {
        // In the real place: on a Mac the folder for temporary files is a link, and the program names what is
        // behind it.
        let real = std::env::temp_dir().canonicalize().unwrap();
        let user = Self {
            root: tempfile::tempdir_in(real).unwrap(),
        };
        fs::create_dir(user.path("bin")).unwrap();
        fs::create_dir_all(user.path(".gemini/config")).unwrap();
        write_program(&user.path("bin/bark"), "#!/bin/sh\n");
        copy_program(Path::new(PROGRAM), &user.path("bin/bark-agy"));
        user
    }

    /// With an `agy` that says its version as Antigravity 1.6.4 does: the number and nothing else.
    fn with_agy() -> Self {
        let user = Self::new();
        user.agy("echo 1.6.4");
        user
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).into_os_string().into_string().unwrap()
    }

    /// With an `agy` that does this, and notes where and how it was started.
    fn agy(&self, does: &str) {
        let does = format!(
            "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$PWD\" \"$*\" \"$AGY_CLI_DISABLE_AUTO_UPDATE\" >> \"$HOME/calls\"\n\
            {does}\n"
        );
        write_program(&self.path("bin/agy"), &does);
    }

    fn calls(&self) -> String {
        fs::read_to_string(self.path("calls")).unwrap_or_default()
    }

    /// A file of Antigravity.
    fn file(&self, name: &str) -> PathBuf {
        self.path(".gemini/config").join(name)
    }

    /// With this under the name `bark` among the servers.
    fn serves(&self, entry: &Value) {
        let all = json!({"mcpServers": {"alpha": {"command": "/bin/a"}, "bark": entry}});
        fs::write(self.file("mcp_config.json"), format!("{all:#}\n")).unwrap();
    }

    /// With this under the name `bark` among the hooks.
    fn hooks(&self, entry: &Value) {
        let all = json!({"alpha": {"Stop": []}, "bark": entry});
        fs::write(self.file("hooks.json"), format!("{all:#}\n")).unwrap();
    }

    /// The hook as `setup --write` puts it there, for the program at this place.
    fn hook(program: &str) -> Value {
        json!({"PreInvocation": [{"type": "command", "command": format!("exec {program} hook"), "timeout": 5}]})
    }

    /// As bark asks: with its own path before the command.
    fn command(&self) -> Command {
        let mut command = Command::new(self.path("bin/bark-agy"));
        command.args(["--bark", &self.text("bin/bark"), "state"]);
        command
            .env("PATH", format!("{}:/usr/bin:/bin", self.text("bin")))
            .env("HOME", self.root.path())
            .env("BARK_RUNTIME_DIR", self.path("run"))
            .env_remove("AGY_CLI_DISABLE_AUTO_UPDATE");
        command
    }

    fn state(&self) -> String {
        said(&mut self.command())
    }
}

/// The longest file of Antigravity that is read for a report, which waits only so long.
const LONGEST: u64 = STATE_READS;
const TOO_LONG: &str = "not looked at, the file is too long";

/// A file of so many spaces.
fn spaces(file: &Path, length: u64) {
    use std::io::Read as _;
    let mut written = fs::File::create(file).unwrap();
    std::io::copy(&mut std::io::repeat(b' ').take(length), &mut written).unwrap();
}

/// What it says. It never fails for what it finds, and says nothing beside it.
fn said(command: &mut Command) -> String {
    let ran = run(command);
    assert!(ran.status.success(), "{ran:?}");
    assert!(ran.stderr.is_empty(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

const NO_RULE: &str = "Rule for received files: missing\n";

fn stands(server: &str, hook: &str) -> String {
    format!("agent: 1.6.4\nServer: {server}\nHook: {hook}\nWaking: off\n{NO_RULE}")
}

const AS_MADE: &str = "as `bark setup agy` makes it";
const NOT_AS_MADE: &str = "not as `bark setup agy` makes it";

/// Every machine gets every extension, so this is the usual case. What is left in the files of an Antigravity
/// that is gone interests nobody.
#[test]
fn without_antigravity_it_says_so_and_nothing_else() {
    let user = User::new();
    user.serves(&json!({"command": user.text("bin/bark"), "args": ["mcp"]}));
    assert_eq!(user.state(), "agent: not found\n");
    // Not one in the folder that it was started in, as `setup` takes none from there.
    write_program(&user.path("agy"), "#!/bin/sh\necho 1.6.4\n");
    let mut command = user.command();
    command
        .env("PATH", ":/usr/bin:/bin")
        .current_dir(user.root.path());
    assert_eq!(said(&mut command), "agent: not found\n");
}

#[test]
fn it_says_the_version_of_antigravity_and_how_server_and_hook_stand() {
    let user = User::with_agy();
    assert_eq!(user.state(), stands("missing", "missing"));
    // Only its version is asked of `agy`, from the root, and without an update of Antigravity on the way.
    assert_eq!(user.calls(), "/|--version|1\n");
    // Not the `agy` that the PATH names from the folder that this was started in, as `setup` takes none from there.
    let mut command = user.command();
    command.env("PATH", "bin:/usr/bin:/bin");
    command.current_dir(user.root.path());
    assert_eq!(said(&mut command), "agent: not found\n");

    let bark = user.text("bin/bark");
    let entry = |command: &str, more: Value| {
        let mut entry = json!({"args": ["mcp"], "command": command});
        entry
            .as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        entry
    };
    for (entry, server) in [
        (entry(&bark, json!({"disabled": false})), "starts this bark"),
        (entry(&bark, json!({})), "starts this bark"),
        (
            entry(&bark, json!({"env": {"A": "1"}, "cwd": "/"})),
            "starts this bark",
        ),
        (
            entry(&bark, json!({"disabled": true})),
            "starts this bark, turned off",
        ),
        (
            entry("/etc/bark", json!({})),
            "starts another bark than this one",
        ),
        (
            entry("bark", json!({})),
            "starts another bark than this one",
        ),
        (
            entry("/usr/bin/other", json!({})),
            "another server has the name",
        ),
        (
            entry(&bark, json!({"url": "http://localhost"})),
            "another server has the name",
        ),
        (
            entry(&bark, json!({"disabled": "no"})),
            "another server has the name",
        ),
        (json!("bark"), "another server has the name"),
    ] {
        user.serves(&entry);
        assert_eq!(user.state(), stands(server, "missing"), "{entry}");
    }
    fs::remove_file(user.file("mcp_config.json")).unwrap();

    let own = user.text("bin/bark-agy");
    let with = |more: Value| {
        let mut hook = User::hook(&own);
        hook.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        hook
    };
    let mut slow = User::hook(&own);
    slow["PreInvocation"][0]["timeout"] = json!(30);
    let mut slow_and_off = slow.clone();
    slow_and_off["enabled"] = json!(false);
    for (entry, hook) in [
        (with(json!({})), AS_MADE.to_owned()),
        (with(json!({"enabled": true})), AS_MADE.to_owned()),
        (
            with(json!({"enabled": false})),
            format!("{AS_MADE}, turned off"),
        ),
        (User::hook("/old/place/bark-agy"), NOT_AS_MADE.to_owned()),
        (slow, NOT_AS_MADE.to_owned()),
        (slow_and_off, format!("{NOT_AS_MADE}, turned off")),
        (
            User::hook("/usr/bin/other"),
            "another hook has the name".to_owned(),
        ),
        (
            with(json!({"Stop": []})),
            "another hook has the name".to_owned(),
        ),
        (json!([]), "another hook has the name".to_owned()),
    ] {
        user.hooks(&entry);
        assert_eq!(user.state(), stands("missing", &hook), "{entry}");
    }
}

/// A file of Antigravity holds the tokens of other servers, and what somebody wrote there. bark hides words that
/// it does not know, but a report is no place to rely on that: nothing of a file and nothing that `agy` prints
/// leaves this program, also not the place of the home.
#[test]
fn nothing_from_the_files_or_from_antigravity_is_in_it() {
    let user = User::new();
    user.agy(&format!("echo {SECRET}; echo 1.6.4; echo {SECRET} >&2"));
    let bark = user.text("bin/bark");
    user.serves(
        &json!({"command": bark, "args": ["mcp"], "env": {SECRET: SECRET}, SECRET: SECRET}),
    );
    let mut hook = User::hook(&user.text("bin/bark-agy"));
    hook[SECRET] = json!(SECRET);
    user.hooks(&hook);
    assert_eq!(
        user.state(),
        stands("starts this bark", "another hook has the name")
    );

    user.serves(&json!({"command": format!("/{SECRET}/bark"), "args": ["mcp", SECRET]}));
    user.hooks(&User::hook(&format!("/{SECRET}/bark-agy")));
    assert_eq!(
        user.state(),
        stands("another server has the name", NOT_AS_MADE)
    );

    for broken in [
        format!("{{\"mcpServers\": {{\"bark\": \"{SECRET}\",}}}}"),
        format!("\"{SECRET}\""),
        format!("{{\"mcpServers\": \"{SECRET}\", \"bark\": 5"),
        "\u{feff}{}".to_owned(),
    ] {
        for file in ["mcp_config.json", "hooks.json"] {
            fs::write(user.file(file), &broken).unwrap();
        }
        assert_eq!(
            user.state(),
            stands("not understood", "not understood"),
            "{broken}"
        );
    }
    // The servers are not where Antigravity keeps them, and something else under bark's name is no server.
    fs::write(
        user.file("mcp_config.json"),
        format!("{{\"mcpServers\": \"{SECRET}\"}}"),
    )
    .unwrap();
    fs::write(
        user.file("hooks.json"),
        format!("{{\"bark\": \"{SECRET}\"}}"),
    )
    .unwrap();
    assert_eq!(
        user.state(),
        stands("not understood", "another hook has the name")
    );
}

/// bark waits ten seconds for this program, and ends it then. A file that is no file, or one without an end, must
/// not use them up.
#[test]
fn a_file_that_never_ends_or_is_too_long_holds_up_nothing() {
    let user = User::with_agy();
    let fifo = Command::new("mkfifo").arg(user.file("hooks.json")).status();
    assert!(fifo.unwrap().success());
    symlink("/dev/zero", user.file("mcp_config.json")).unwrap();
    let before = Instant::now();
    assert_eq!(user.state(), stands("not understood", "not understood"));
    assert!(
        before.elapsed() < Duration::from_secs(9),
        "{:?}",
        before.elapsed()
    );

    for file in ["mcp_config.json", "hooks.json"] {
        fs::remove_file(user.file(file)).unwrap();
        // More than Antigravity ever keeps there, and all of it spaces, which would be an empty file.
        spaces(&user.file(file), LONGEST + 1);
    }
    assert_eq!(user.state(), stands(TOO_LONG, TOO_LONG));
    // One byte less is read, and is an empty file. Of the hooks, that says nothing: somebody may be saving them.
    for file in ["mcp_config.json", "hooks.json"] {
        spaces(&user.file(file), LONGEST);
    }
    assert_eq!(user.state(), stands("missing", "not understood"));
    // A link to nothing is not a missing file: Antigravity would write through it.
    for file in ["mcp_config.json", "hooks.json"] {
        fs::remove_file(user.file(file)).unwrap();
        symlink(user.path("nowhere"), user.file(file)).unwrap();
    }
    assert_eq!(user.state(), stands("not understood", "not understood"));
}

#[test]
fn an_antigravity_that_says_no_version_or_hangs_holds_up_nothing() {
    let user = User::new();
    for (version, agent) in [
        ("echo zebra", "says nothing"),
        ("echo v1.6.4", "says nothing"),
        ("true", "says nothing"),
        ("echo 1.6.4; exit 1", "1.6.4"),
        ("echo 1.7.0-rc.2", "1.7.0-rc.2"),
        // Only a line that is a version as a whole. A number somewhere may be anything, such as an address.
        ("echo 'agy 1.6.4'", "says nothing"),
        ("echo '1.6.4 zebra'", "says nothing"),
        ("echo ' 1.6.4'", "says nothing"),
        ("echo 192.0.2.77", "says nothing"),
        ("echo 1.2-192.0.2.77", "says nothing"),
        ("echo 'proxy 192.0.2.77'; echo 1.6.4", "1.6.4"),
        // What it wrote about errors is no answer.
        ("echo 1.6.4 >&2", "says nothing"),
        // Of 16384 bytes that are read, these are the last: the line went on, and is not taken for a whole one.
        (
            "head -c 16378 /dev/zero | tr '\\0' x; echo; echo 1.6.47",
            "says nothing",
        ),
        (
            "head -c 16378 /dev/zero | tr '\\0' x; echo; printf 1.6.4",
            "1.6.4",
        ),
    ] {
        user.agy(version);
        let expected =
            format!("agent: {agent}\nServer: missing\nHook: missing\nWaking: off\n{NO_RULE}");
        assert_eq!(user.state(), expected, "{version}");
    }
    // The files say how bark stands there, also when Antigravity says nothing. It is asked once.
    fs::remove_file(user.path("calls")).unwrap();
    user.agy("exec sleep 60");
    user.hooks(&User::hook(&user.text("bin/bark-agy")));
    let before = Instant::now();
    let expected =
        format!("agent: does not answer\nServer: missing\nHook: {AS_MADE}\nWaking: off\n{NO_RULE}");
    assert_eq!(user.state(), expected);
    // bark ends an extension that takes longer than this for `state`. Antigravity was given all the time that
    // it gets, and an answer may come later than that by `ASK_SLACK`: both together must be over before.
    let took = before.elapsed();
    assert!(took + ASK_SLACK < STATE_PATIENCE, "{took:?}");
    assert_eq!(user.calls(), "/|--version|1\n");
    // A program that this user may run, written for one that nobody may run. Not an empty file, and not one
    // that is no program at all: a Mac hands both to the shell.
    fs::write(user.path("bin/none"), "").unwrap();
    write_program(
        &user.path("bin/agy"),
        &format!("#!{}\n", user.text("bin/none")),
    );
    let expected =
        format!("agent: does not start\nServer: missing\nHook: {AS_MADE}\nWaking: off\n{NO_RULE}");
    assert_eq!(user.state(), expected);
    // And one written for a program that is not there. `agy` itself was found, so it is not "not found", and
    // the files still say how bark stands.
    write_program(&user.path("bin/agy"), "#!/nowhere/none\n");
    assert_eq!(user.state(), expected);
}

/// `setup` stops at each of these and says why. A report goes on.
#[test]
fn it_ends_well_whatever_is_missing() {
    let user = User::with_agy();
    for home in [None, Some("relative"), Some("")] {
        let mut command = user.command();
        match home {
            Some(home) => command.env("HOME", home),
            None => command.env_remove("HOME"),
        };
        // The stand-in notes its calls in the home, and has none here.
        let said = said(&mut command);
        assert_eq!(said, "agent: 1.6.4\nSettings: not found\n", "{home:?}");
    }
    // No folder of Antigravity yet: nothing is in it.
    fs::remove_dir_all(user.path(".gemini")).unwrap();
    assert_eq!(user.state(), stands("missing", "missing"));
}

/// Somebody who asks by hand names no bark. Then it is the one next to this program, and without one there no
/// entry starts "this bark".
#[test]
fn without_a_bark_named_it_takes_the_one_next_to_it() {
    let user = User::with_agy();
    let state = || {
        let mut alone = Command::new(user.path("bin/bark-agy"));
        let named = user.command();
        let set = named
            .get_envs()
            .filter_map(|(name, value)| Some((name, value?)));
        alone.arg("state").envs(set);
        said(&mut alone)
    };
    user.serves(&json!({"command": user.text("bin/bark"), "args": ["mcp"]}));
    assert_eq!(state(), stands("starts this bark", "missing"));
    user.serves(&json!({"command": "/etc/bark", "args": ["mcp"]}));
    assert_eq!(
        state(),
        stands("starts another bark than this one", "missing")
    );
    user.serves(&json!({"command": user.text("bin/bark"), "args": ["mcp"]}));
    fs::remove_file(user.path("bin/bark")).unwrap();
    assert_eq!(
        state(),
        stands("starts another bark than this one", "missing")
    );
    // The bark that asks need not be a program at its place: that is not for a report to judge.
    assert_eq!(user.state(), stands("starts this bark", "missing"));
}

/// A path is one of the names of a file. Whoever put bark where the PATH finds it by a link has two, and bark
/// names itself by the one or the other: on Linux by the real file, on a Mac by the link. So "this bark" is the
/// file, and the same holds for this program in the hook.
#[test]
fn a_link_to_this_bark_is_this_bark_and_a_copy_is_not() {
    let user = User::with_agy();
    fs::create_dir(user.path("links")).unwrap();
    for program in ["bark", "bark-agy"] {
        symlink(
            user.path("bin").join(program),
            user.path("links").join(program),
        )
        .unwrap();
    }
    let server = |command: String| json!({"command": command, "args": ["mcp"]});
    // The entry names the link, and bark asks by the real file.
    user.serves(&server(user.text("links/bark")));
    user.hooks(&User::hook(&user.text("links/bark-agy")));
    let by_link = "starts this bark, by another path";
    let made_by_link = format!("{AS_MADE}, by another path");
    assert_eq!(user.state(), stands(by_link, &made_by_link));
    // Turned off comes last.
    let mut off = User::hook(&user.text("links/bark-agy"));
    off["enabled"] = json!(false);
    user.hooks(&off);
    let mut server_off = server(user.text("links/bark"));
    server_off["disabled"] = json!(true);
    user.serves(&server_off);
    assert_eq!(
        user.state(),
        stands(
            &format!("{by_link}, turned off"),
            &format!("{made_by_link}, turned off")
        )
    );
    user.hooks(&User::hook(&user.text("links/bark-agy")));
    // The other way round.
    user.serves(&server(user.text("bin/bark")));
    let mut command = user.command();
    command.args(["--bark", &user.text("links/bark")]);
    assert_eq!(said(&mut command), stands(by_link, &made_by_link));
    // A second name of the file is another bark: what lies beside it is not what lies beside this one.
    fs::create_dir(user.path("seconds")).unwrap();
    for program in ["bark", "bark-agy"] {
        fs::hard_link(
            user.path("bin").join(program),
            user.path("seconds").join(program),
        )
        .unwrap();
    }
    user.serves(&server(user.text("seconds/bark")));
    user.hooks(&User::hook(&user.text("seconds/bark-agy")));
    assert_eq!(
        user.state(),
        stands("starts another bark than this one", NOT_AS_MADE)
    );
    // The same name and the same bytes somewhere else are another program: it may be an older one tomorrow.
    fs::create_dir(user.path("copies")).unwrap();
    for program in ["bark", "bark-agy"] {
        copy_program(
            &user.path("bin").join(program),
            &user.path("copies").join(program),
        );
    }
    user.serves(&server(user.text("copies/bark")));
    user.hooks(&User::hook(&user.text("copies/bark-agy")));
    assert_eq!(
        user.state(),
        stands("starts another bark than this one", NOT_AS_MADE)
    );
    // A path that is not a full one is no file to look at from here: Antigravity starts it from its own folder.
    user.serves(&server("bark".to_owned()));
    let mut command = user.command();
    command.current_dir(user.path("bin"));
    assert_eq!(
        said(&mut command),
        stands("starts another bark than this one", NOT_AS_MADE)
    );
    // Where the bark that asks is gone, the texts decide.
    user.serves(&server(user.text("links/bark")));
    fs::remove_file(user.path("bin/bark")).unwrap();
    assert_eq!(
        user.state(),
        stands("starts another bark than this one", NOT_AS_MADE)
    );
    let mut command = user.command();
    command.args(["--bark", &user.text("links/bark")]);
    assert_eq!(said(&mut command), stands("starts this bark", NOT_AS_MADE));
}

#[test]
fn it_says_how_the_rule_for_received_files_stands() {
    let user = User::with_agy();
    let settings = user.path(".gemini/antigravity-cli/settings.json");
    fs::create_dir(settings.parent().unwrap()).unwrap();
    let ours = format!(
        "read_file({}/.local/share/bark/files)",
        user.text("").trim_end_matches('/')
    );
    for (text, says) in [
        (
            json!({"permissions": {"allow": [ours]}}).to_string(),
            "there",
        ),
        (
            json!({"permissions": {"allow": [ours], "ask": ["read_file(*)"]}}).to_string(),
            "there, but another rule goes before it",
        ),
        (json!({"permissions": 7}).to_string(), "not understood"),
        (SECRET.to_owned(), "not understood"),
        (" ".repeat(usize::try_from(LONGEST).unwrap() + 1), TOO_LONG),
    ] {
        fs::write(&settings, text).unwrap();
        let state = user.state();
        let last = state.lines().last().unwrap();
        assert_eq!(last, format!("Rule for received files: {says}"));
    }
}
