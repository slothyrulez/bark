#![deny(clippy::disallowed_methods)]

mod agents;
mod background;
mod bug_report;
mod claude;
mod extension;
mod json;
mod mcp;
mod pair;
mod private;
mod report;
mod restart;
mod service;
mod setup;
mod starter;
mod words;

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use bark_node::{
    ALREADY_RUNNING, Client, Folders, LOGGED, MachineName, MessageId, Node, NodeError, SessionName,
    VERSION, launch, log_to_file,
};
use clap::{Parser, Subcommand};
use tokio::signal::unix::{SignalKind, signal};

/// What `bark service` does.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Show,
    Write,
    Remove,
}

/// A secure transport for agents.
#[derive(Parser)]
#[command(version = VERSION.as_str(), arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

const JOIN_HELP: &str = "\
{about}

{usage-heading} {usage}

Arguments:
  [CODE]   What `bark invite` shows on the other machine. Without it, it is asked for, or read from the input: so it does not stay in the history of the shell
  <LABEL>  What the other machine is called here

Options:
{options}";

#[derive(Subcommand)]
enum Command {
    /// Run the node, which keeps and delivers the messages. Sessions start it when they need it.
    Node {
        /// Leave the terminal that started it.
        #[arg(long, hide = true)]
        background: bool,
    },
    /// Start the node in the background.
    #[command(hide = true)]
    StartNode,
    /// Serve one Claude Code session over MCP. Claude Code starts this, not you.
    Mcp,
    /// Tell a Claude Code session about its mail. Claude Code runs this on its events, not you.
    #[command(subcommand)]
    Hook(Hook),
    /// Show the paired machines, the mailboxes, and what is queued and why.
    Status {
        /// For other programs. Without a node it says so and does not fail.
        #[arg(long)]
        json: bool,
    },
    /// Pair with another machine: show a code for it, and wait until it has joined.
    Invite {
        /// What the other machine is called here.
        label: MachineName,
    },
    /// Pair with the machine that showed the code.
    // For clap both words may be missing: it has no rule for a first one that may, which also holds after a `--`.
    // So its own list would say that the name may be left out.
    #[command(override_usage = "bark join [CODE] <LABEL>", help_template = JOIN_HELP)]
    Join {
        code: Option<String>,
        // As text: clap would repeat what is no `MachineName`, and that may be the code.
        label: Option<String>,
    },
    /// Show the paired machines.
    Peers,
    /// End the pairing with a machine. What still waits for it is not sent any more.
    Unpair {
        /// What the other machine is called here.
        label: MachineName,
    },
    /// Show what happened to each message, without what it says.
    Log {
        /// Only this message.
        id: Option<MessageId>,
        /// How many messages, the newest ones, at most 1000.
        #[arg(long, default_value_t = 20, value_name = "N", conflicts_with = "id",
            value_parser = clap::value_parser!(u16).range(1..=LOGGED as i64))]
        last: u16,
        /// Look for damage in the history of steps, and show no messages. Fails if there is any.
        #[arg(long, conflicts_with_all = ["id", "last"])]
        check: bool,
        /// For other programs. Without a node it says so and does not fail.
        #[arg(long, conflicts_with = "check")]
        json: bool,
    },
    /// Stop the node and start the installed one, such as after an update or a change of the configuration.
    /// Sessions connect again by themselves, and no message is lost.
    Restart,
    /// Wake an idle session on this machine, to see whether bark can. It sends no message.
    Test {
        /// Its name, as `bark status` shows it.
        name: SessionName,
    },
    /// Write a file that helps to find a bug, with nothing private in it. It is not sent anywhere.
    Report,
    /// Show what bark needs in the agent programs on this computer, and add it only when asked.
    Setup {
        /// One agent program only, by the name of its part of bark without `bark-`, such as `codex`. Without
        /// one it is every agent program that bark knows and finds.
        agent: Option<String>,
        /// Add it.
        #[arg(long)]
        write: bool,
        /// Take it out again.
        #[arg(long, conflicts_with = "write")]
        remove: bool,
    },
    /// Show how the node would run as a systemd user service, from your login on, and set
    /// that up only when asked.
    Service {
        /// Set it up.
        #[arg(long)]
        write: bool,
        /// Take it out again.
        #[arg(long, conflicts_with = "write")]
        remove: bool,
    },
}

#[derive(Subcommand)]
enum Hook {
    /// Wait in the background until there is mail, and then start a turn.
    Wait,
    /// Say how much is unread.
    Unread,
}

fn main() -> ExitCode {
    let command = match Cli::try_parse() {
        Ok(Cli { command }) => command,
        Err(error) => {
            // clap repeats what it does not understand.
            if error.use_stderr() && !pair::given().is_empty() {
                let _ = writeln!(io::stderr(), "bark: {}", pair::MISPLACED);
            } else {
                let _ = error.print();
            }
            // Not clap's 2. From an outdated hook it would reject every prompt of the user.
            return ExitCode::from(u8::from(error.use_stderr()));
        }
    };
    let result = match command {
        Command::Node { background } => node(background).map(|()| ExitCode::SUCCESS),
        Command::StartNode => start_node(),
        Command::Mcp => mcp::serve().map(|()| ExitCode::SUCCESS),
        Command::Hook(Hook::Wait) => extension::run(claude::NAME, &["hook", "wait"]),
        Command::Hook(Hook::Unread) => extension::run(claude::NAME, &["hook", "unread"]),
        Command::Status { json: true } => json::status(),
        Command::Status { json: false } => report::status(),
        Command::Peers => report::peers(),
        Command::Invite { label } => pair::invite(label),
        Command::Join { code, label } => pair::join(code, label),
        Command::Unpair { label } => pair::unpair(label),
        Command::Log { check: true, .. } => report::check(),
        Command::Log {
            id,
            last,
            json: true,
            ..
        } => json::log(id, last),
        Command::Log { id, last, .. } => report::log(id, last),
        Command::Restart => restart::restart(),
        Command::Test { name } => report::test(&name),
        Command::Report => bug_report::write(),
        Command::Setup {
            agent,
            write,
            remove,
        } => setup::setup(
            agent.as_deref(),
            match (write, remove) {
                (true, _) => setup::Does::Write,
                (_, true) => setup::Does::Remove,
                _ => setup::Does::Show,
            },
        ),
        Command::Service { write, remove } => service::service(match (write, remove) {
            (true, _) => Change::Write,
            (_, true) => Change::Remove,
            _ => Change::Show,
        }),
    };
    match result {
        Ok(code) => code,
        Err(error) => {
            let said = error.to_string();
            // Such as one that repeats the name that it does not find.
            let said = match pair::repeats_code(&said) {
                true => pair::MISPLACED,
                false => &said,
            };
            let _ = writeln!(io::stderr(), "bark: {said}");
            match error.downcast_ref() {
                Some(NodeError::Running(_)) => ExitCode::from(ALREADY_RUNNING),
                _ => ExitCode::FAILURE,
            }
        }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn start_node() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    // At most three seconds for the service and its node. Then it starts the node itself.
    let until = Instant::now() + Duration::from_secs(3);
    if service::start(&folders, until) && started(&folders, until).await {
        return Ok(ExitCode::SUCCESS);
    }
    let ended = launch(&folders, &std::env::current_exe()?).await?;
    // The node said why.
    let code = ended.code().and_then(|code| u8::try_from(code).ok());
    Ok(code.map_or(ExitCode::FAILURE, ExitCode::from))
}

#[tokio::main(flavor = "current_thread")]
async fn node(background: bool) -> Result<(), Box<dyn std::error::Error>> {
    if background {
        // Its own session, so closing the terminal or Ctrl-C in it does not reach the node. systemd
        // starts it in one already: that is refused, and is well. A job of a shell is refused too, and must not run: it leads
        // only its group and stays on the terminal. What tells them apart is that the leader of a session may not even get the
        // group that it has. Not `getsid`: in a container the leader may be outside, and rustix must not get the 0 that the
        // kernel says then.
        if let Err(error) = rustix::process::setsid()
            && rustix::process::setpgid(None, None) != Err(rustix::io::Errno::PERM)
        {
            return Err(error.into());
        }
    }
    // Before the node starts, so that a signal never finds it half started.
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let credentials = std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from);
    let node = Node::start(&folders, credentials.as_deref()).await?;
    if background {
        log_to_file(&folders);
    }
    node.run(async {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
            _ = hangup.recv() => {}
        }
    })
    .await;
    Ok(())
}

/// Whether the node that systemd started can be reached by `until`.
async fn started(folders: &Folders, until: Instant) -> bool {
    loop {
        if Client::connect(folders).await.is_ok() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
