//! What bark needs in Claude Code: its entries there, and the hooks that wake a session. `bark setup` and
//! `bark hook` start it.

#![deny(clippy::disallowed_methods)]

mod hook;
mod rule;
mod setup;
mod title;

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use bark_client::{EXTENSION, WAKE_OFF};
use clap::{Parser, Subcommand};

use setup::Change;

/// How long the node may take to start.
const PATIENCE: Duration = Duration::from_secs(10);

/// The part of bark that belongs to Claude Code. bark starts it, not you.
#[derive(Parser)]
#[command(version = EXTENSION.as_str(), arg_required_else_help = true)]
struct Cli {
    /// The bark that started this. Claude Code gets its path, and it starts the node.
    #[arg(long, value_name = "PATH")]
    bark: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// `bark hook`.
    #[command(subcommand)]
    Hook(Hook),
    /// `bark setup`.
    Setup {
        #[arg(long)]
        write: bool,
        #[arg(long, conflicts_with = "write")]
        remove: bool,
    },
    /// What `bark report` says about Claude Code. bark asks for it.
    State,
    /// Say in a word whether sessions can read the files that other agents sent. `bark status` asks for it.
    Reads,
    /// Say with 3 that no hook wakes this session. Anything else is a no: bark wakes no session of Claude Code with this,
    /// because the hooks do. bark asks for it.
    Wake {
        /// Only ask. Without it nothing else happens either.
        #[arg(long)]
        ask: bool,
    },
}

#[derive(Subcommand)]
enum Hook {
    Wait,
    Unread,
}

fn main() -> ExitCode {
    let Cli { bark, command } = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            // Not clap's 2. As a hook it would reject every prompt of the user.
            return ExitCode::from(u8::from(error.use_stderr()));
        }
    };
    let result = match command {
        Command::Hook(Hook::Wait) => hook::wait(&bark),
        Command::Hook(Hook::Unread) => hook::unread(),
        Command::Setup { write, remove } => {
            let change = match (write, remove) {
                (true, _) => Change::Write,
                (_, true) => Change::Remove,
                _ => Change::Show,
            };
            setup::setup(change, &bark)
        }
        Command::State => {
            let lines = setup::state(&bark).join("\n");
            let said = writeln!(io::stdout(), "{lines}");
            said.map(|()| ExitCode::SUCCESS).map_err(Into::into)
        }
        Command::Reads => {
            let said = setup::reads(&bark).map_or("", |reads| reads.word());
            let said = writeln!(io::stdout(), "{said}");
            said.map(|()| ExitCode::SUCCESS).map_err(Into::into)
        }
        Command::Wake { ask: _ } if hook::never_waits() => Ok(WAKE_OFF.into()),
        Command::Wake { ask: _ } => {
            Err("a session of Claude Code is woken by its hooks, not by this".into())
        }
    };
    result.unwrap_or_else(|error| {
        let _ = writeln!(io::stderr(), "bark: {error}");
        ExitCode::FAILURE
    })
}
