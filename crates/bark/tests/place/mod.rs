//! A place for a node of its own, for the tests that run the real program.
#![allow(dead_code, reason = "each test file uses a part of it")]

use std::fs;
use std::fs::DirBuilder;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Instant;

use bark_node::{Client, Folders, Reply, Request};
use bark_testkit::process::LIMIT;
use bark_testkit::wait::{DEADLINE, poll_for, poll_until};
use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;

pub const BARK: &str = env!("CARGO_BIN_EXE_bark");

/// The extension for this agent that Cargo built, next to bark. Cargo builds it only with `--workspace`, and
/// otherwise leaves an old one there, which would hide a mistake. And only because each extension has a test in
/// its `tests/`: without one, Cargo builds no program for it, and a new clone has none here.
pub fn extension(agent: &str) -> PathBuf {
    let why = "run the tests with --workspace";
    let name = format!("bark-{agent}");
    let program = Path::new(BARK).with_file_name(&name);
    let changed = |file: &Path| fs::metadata(file).and_then(|it| it.modified());
    let built = changed(&program).unwrap_or_else(|_| panic!("{name} is not built: {why}"));
    // Its own source, and that of what it is made of.
    let own = format!("extensions/{name}");
    let made_of = [own.as_str(), "crates/bark-client", "crates/bark-proto"];
    let mut folders: Vec<_> = made_of
        .iter()
        .map(|it| bark_testkit::repository().join(it).join("src"))
        .collect();
    while let Some(folder) = folders.pop() {
        for file in fs::read_dir(folder).unwrap() {
            let file = file.unwrap().path();
            if file.is_dir() {
                folders.push(file);
            } else if file.extension().is_some_and(|it| it == "rs") {
                let newer = changed(&file).unwrap() > built;
                assert!(!newer, "{name} is older than {}: {why}", file.display());
            }
        }
    }
    program
}

/// Puts bark there, and next to it the extensions for these agents: what it hands over to. As another name of
/// the same file where that works, because bark is large. Else as a copy.
pub fn copy(bark: &Path, agents: &[&str]) {
    let put = |from: &Path, to: &Path| {
        if fs::hard_link(from, to).is_err() {
            bark_testkit::process::copy_program(from, to);
        }
    };
    put(Path::new(BARK), bark);
    for agent in agents {
        let name = format!("bark-{agent}");
        put(&extension(agent), &bark.with_file_name(name));
    }
}

/// A folder with bark and these extensions and nothing else, in the folder that Cargo has for tests, under this
/// name: the same one for every test that asks for it, so its path is known when the tests are built. Each file is
/// another name of the one that Cargo built, and is put there anew when that one is newer: by a rename, since
/// other tests start it at the same time.
pub fn only(name: &str, agents: &[&str]) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    fs::create_dir_all(&folder).unwrap();
    let mut files = vec![(PathBuf::from(BARK), folder.join("bark"))];
    for agent in agents {
        files.push((extension(agent), folder.join(format!("bark-{agent}"))));
    }
    for (from, to) in files {
        let built = fs::metadata(&from).unwrap();
        let same = |there: fs::Metadata| {
            use std::os::unix::fs::MetadataExt as _;
            // The same file, or a copy that was made after it was built.
            (there.dev(), there.ino()) == (built.dev(), built.ino())
                || (there.len() == built.len()
                    && there.modified().unwrap() >= built.modified().unwrap())
        };
        if fs::metadata(&to).is_ok_and(same) {
            continue;
        }
        let new = folder.join(format!(".new-{}", std::process::id()));
        let _ = fs::remove_file(&new);
        if fs::hard_link(&from, &new).is_err() {
            bark_testkit::process::copy_program(&from, &new);
        }
        fs::rename(&new, &to).unwrap();
        // It stays when another test was as fast: a rename does nothing between two names of the same file.
        let _ = fs::remove_file(&new);
    }
    folder
}

/// A folder with bark and these extensions, and nothing else: next to the bark that Cargo built lies whatever
/// was built last. It is in the folder that Cargo has for tests, on the same disk, so that no test has a copy of
/// its own.
pub fn beside(agents: &[&str]) -> TempDir {
    let folder = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    copy(&folder.path().join("bark"), agents);
    folder
}

/// Ends all that it finds there when the test is over, whoever started it: the node, and whatever would start one.
pub struct Place {
    pub folders: Folders,
    root: TempDir,
}

impl Place {
    pub fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folders = Folders {
            config: root.path().join("config"),
            data: root.path().join("data"),
            runtime: root.path().join("run"),
        };
        DirBuilder::new()
            .mode(0o500)
            .create(root.path().join("closed"))
            .unwrap();
        Self { folders, root }
    }

    /// For a bark that belongs here, and the node that it may start. Nobody can write to its temporary
    /// folder: the database would put whole messages there, not encrypted.
    ///
    /// And with a home where nobody ever was: `bark status` asks the parts of bark how the agent programs of the user stand, and
    /// those of whoever runs the tests are none of its business.
    pub fn environment(&self) -> [(&'static str, PathBuf); 6] {
        let closed = self.root.path().join("closed");
        [
            ("BARK_CONFIG_DIR", self.folders.config.clone()),
            ("BARK_DATA_DIR", self.folders.data.clone()),
            ("BARK_RUNTIME_DIR", self.folders.runtime.clone()),
            ("TMPDIR", closed.clone()),
            ("TURSO_TMPDIR", closed),
            ("HOME", self.root.path().join("home")),
        ]
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(BARK);
        command
            .arg("node")
            .envs(self.environment())
            .stderr(Stdio::piped());
        command
    }

    /// In the foreground, as a service would run it. It has started when it answers: before, it still
    /// works on its socket.
    pub async fn node(&self) -> Child {
        let child = self.command().spawn().unwrap();
        let until = Instant::now() + LIMIT;
        while !self.answers().await {
            assert!(Instant::now() < until, "the node did not start");
            tokio::time::sleep(bark_testkit::wait::INTERVAL).await;
        }
        child
    }

    async fn answers(&self) -> bool {
        match Client::connect(&self.folders).await {
            Ok(mut client) => client.ask(&Request::Version).await.is_ok(),
            Err(_) => false,
        }
    }

    pub async fn session(&self, folder: &str) -> Client {
        let client = Client::connect_or_start(&self.folders, Path::new(BARK), DEADLINE);
        let mut client = client.await.unwrap();
        let request = Request::Enter {
            folder: folder.into(),
            before: None,
            conversation: None,
            window: None,
            agent: None,
            shares_parent: false,
            starters: None,
            is_certain: false,
        };
        let reply = ask(&mut client, &request).await;
        assert!(matches!(reply, Reply::Entered(_)), "{reply:?}");
        client
    }

    /// The sessions start another one after a second.
    pub fn kill(&self) {
        let nodes = self.nodes();
        for node in &nodes {
            kill_process(*node, Signal::KILL).unwrap();
        }
        poll_until("the node is gone", || {
            let now = self.nodes();
            nodes.iter().all(|node| !now.contains(node))
        });
    }

    /// The nodes of this place that run now.
    pub fn nodes(&self) -> Vec<Pid> {
        self.running("node")
    }

    /// The only node. When several clients start one at once, the others stop again.
    pub fn the_node(&self) -> Pid {
        poll_for("one node", || match self.nodes()[..] {
            [node] if self.running("start-node").is_empty() => Some(node),
            _ => None,
        })
    }

    fn running(&self, what: &str) -> Vec<Pid> {
        let all = self.all().into_iter();
        all.filter(|(_, its)| its == what)
            .map(|(pid, _)| pid)
            .collect()
    }

    /// Every process that was started for this place, with its first argument. `ps` shows the environment of one's own
    /// processes.
    #[cfg(target_os = "macos")]
    fn all(&self) -> Vec<(Pid, String)> {
        let mut its = format!(" BARK_DATA_DIR={} ", self.folders.data.display());
        // It writes such a sign in its own way. What is before it has the name of this place already.
        its.truncate(its.find(char::is_control).unwrap_or(its.len()));
        let ps = Command::new("ps")
            .args(["-axEww", "-o", "pid=,command="])
            .output();
        let listed = String::from_utf8_lossy(&ps.unwrap().stdout).into_owned();
        let found = listed
            .lines()
            .filter(|line| format!("{line} ").contains(&its));
        let pids = found.filter_map(|line| {
            let mut words = line.split_whitespace();
            let pid = Pid::from_raw(words.next()?.parse().ok()?)?;
            Some((pid, words.nth(1).unwrap_or_default().to_owned()))
        });
        pids.collect()
    }

    /// Every process that was started for this place, with its first argument. Also one that has just been made and does
    /// not run its own program yet: until then it has the environment of the one that made it.
    #[cfg(target_os = "linux")]
    fn all(&self) -> Vec<(Pid, String)> {
        let its = format!("BARK_DATA_DIR={}\0", self.folders.data.display());
        let mut all = Vec::new();
        for entry in fs::read_dir("/proc").unwrap().flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|pid| pid.parse().ok()) else {
                continue;
            };
            let environment = fs::read(entry.path().join("environ")).unwrap_or_default();
            let command = fs::read(entry.path().join("cmdline")).unwrap_or_default();
            let what = command.split(|byte| *byte == 0).nth(1).unwrap_or_default();
            if String::from_utf8_lossy(&environment).contains(&its) {
                let what = String::from_utf8_lossy(what).into_owned();
                all.extend(Pid::from_raw(pid).map(|pid| (pid, what)));
            }
        }
        all
    }
}

/// What the node answers.
pub async fn ask(client: &mut Client, request: &Request) -> Reply {
    let reply = tokio::time::timeout(LIMIT, client.ask(request)).await;
    reply.expect("the node did not answer").unwrap()
}

impl Drop for Place {
    fn drop(&mut self) {
        // Not only the nodes: a server or a hook that is still there starts another one. Again and again, because one may
        // be about to start.
        poll_until("all that ran here is gone", || {
            let all = self.all();
            for (process, _) in &all {
                let _ = kill_process(*process, Signal::KILL);
            }
            all.is_empty()
        });
        let _ = &self.root;
    }
}

/// This test starts a session in `/src/web`, before any node runs.
pub async fn enter_here(store: &mut bark_store::Store) -> bark_proto::SessionName {
    let session = bark_node::Holder {
        session: bark_node::Process::with(std::process::id().cast_signed()).unwrap(),
        server: None,
        parent: None,
    };
    let session = session.stored();
    let comer = bark_store::Comer {
        process: Some(&session),
        ..bark_store::Comer::default()
    };
    let folder = Path::new("/src/web");
    store.enter_as(folder, &comer).await.unwrap()
}
