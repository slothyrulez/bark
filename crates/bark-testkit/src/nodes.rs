//! Two nodes, each with folders of its own, and the network of [`crate::network`] between them. Each
//! runs as a process of its own: a port that a node closes in the test's own process stays taken for
//! a few seconds.

use std::fs::{self, DirBuilder};
use std::net::SocketAddr;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use tempfile::TempDir;

use crate::network::{Network, Weather, own_address};
use crate::process::ended;

/// One machine. Its process is killed at the end of the test, and its folders deleted.
#[derive(Debug)]
pub struct Node {
    pub config: PathBuf,
    pub data: PathBuf,
    pub runtime: PathBuf,
    /// Where it listens, as its configuration says.
    pub listen: SocketAddr,
    program: PathBuf,
    closed: PathBuf,
    child: Option<Child>,
    _root: TempDir,
}

impl Node {
    fn new(program: &Path) -> Self {
        let root = tempfile::tempdir().expect("a folder for the test");
        let [config, data, runtime] = ["config", "data", "run"].map(|name| root.path().join(name));
        DirBuilder::new()
            .mode(0o700)
            .create(&config)
            .expect("a folder for the configuration");
        // The database would put whole messages in its temporary folder, not encrypted.
        let closed = root.path().join("closed");
        DirBuilder::new()
            .mode(0o500)
            .create(&closed)
            .expect("a folder that nobody can write to");
        let listen = own_address();
        let text = format!("listen = \"{listen}\"\n");
        fs::write(config.join("config.toml"), text).expect("the configuration is written");
        Self {
            config,
            data,
            runtime,
            closed,
            listen,
            program: program.into(),
            child: None,
            _root: root,
        }
    }

    /// The program, with these arguments, for this node's folders.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .env("BARK_CONFIG_DIR", &self.config)
            .env("BARK_DATA_DIR", &self.data)
            .env("BARK_RUNTIME_DIR", &self.runtime)
            .env("TMPDIR", &self.closed)
            .env("TURSO_TMPDIR", &self.closed);
        command
    }

    /// Runs `node` in the foreground, as a service would. It writes its log to its data folder.
    pub fn start(&mut self) {
        assert!(self.child.is_none(), "it runs already");
        let mut command = self.command(&["node"]);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self.child = Some(command.spawn().expect("the program starts"));
    }

    /// As if the machine lost its power: nothing is closed.
    pub fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            // It may have ended by itself.
            let _ = child.kill();
            ended(&mut child);
        }
    }

    /// Its process, while it runs.
    pub fn pid(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Two machines in one line, with the network between them. Nothing runs before [`Two::start`], so
/// that the test can first write what both should know, such as that they are paired.
#[derive(Debug)]
pub struct Two {
    pub one: Node,
    pub other: Node,
    pub network: Network,
}

impl Two {
    /// `program` is `bark`, or what stands in for it.
    pub fn new(program: &Path) -> Self {
        let (one, other) = (Node::new(program), Node::new(program));
        let network = Network::between(one.listen, other.listen);
        Self {
            one,
            other,
            network,
        }
    }

    /// Where `one` reaches `other`: an address of the network, not the one that `other` listens on.
    pub fn reaches_other(&self) -> SocketAddr {
        self.network.to_other.at()
    }

    /// Where `other` reaches `one`.
    pub fn reaches_one(&self) -> SocketAddr {
        self.network.to_one.at()
    }

    /// Both ways.
    pub fn set(&self, weather: Weather) {
        self.network.set(weather);
    }

    pub fn start(&mut self) {
        self.one.start();
        self.other.start();
    }
}
