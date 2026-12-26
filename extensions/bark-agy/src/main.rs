//! What bark needs in Antigravity: its entry among the servers there, and a hook that tells a window about
//! unread mail.

#![deny(clippy::disallowed_methods)]

mod hook;
mod setup;

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use bark_client::EXTENSION;
use clap::{Parser, Subcommand};

use setup::Change;

/// The part of bark that belongs to Antigravity.
#[derive(Parser)]
#[command(version = EXTENSION.as_str(), arg_required_else_help = true)]
struct Cli {
    /// The bark that Antigravity shall start, with its full path. Without it, the one next to this program.
    #[arg(long, value_name = "PATH", global = true)]
    bark: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what bark needs in Antigravity, and add it only when asked.
    Setup {
        /// Add bark's server and its hook to Antigravity.
        #[arg(long)]
        write: bool,
        /// Take them out again.
        #[arg(long, conflicts_with = "write")]
        remove: bool,
    },
    /// What Antigravity runs before a model call: it tells a window about unread mail.
    Hook,
    /// What `bark report` says about Antigravity. bark asks for it.
    State,
}

fn main() -> ExitCode {
    // Antigravity runs `bark-agy hook` and takes one JSON object for an answer, whatever else is on the line.
    let is_hook = std::env::args_os()
        .nth(1)
        .is_some_and(|first| first == "hook");
    let Cli { bark, command } = match Cli::try_parse() {
        Ok(cli) => cli,
        // But somebody who asks for help gets it.
        Err(error) if is_hook && error.use_stderr() => {
            let _ = io::stdout().write_all(hook::NOTHING.as_bytes());
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            let _ = error.print();
            // Not clap's 2, as in the other parts: what starts this may take 2 for something else.
            return ExitCode::from(u8::from(error.use_stderr()));
        }
    };
    let said = match command {
        Command::Hook => Ok((hook::answer(), 0)),
        Command::State => Ok((setup::state(bark.as_deref()), 0)),
        Command::Setup { write, remove } => {
            let change = match (write, remove) {
                (true, _) => Change::Write,
                (_, true) => Change::Remove,
                _ => Change::Show,
            };
            setup::setup(change, bark.as_deref())
        }
    };
    match said {
        // `setup` alone says with how it ends what `--write` would do.
        Ok((said, code)) => {
            let _ = io::stdout().write_all(said.as_bytes());
            ExitCode::from(code)
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "bark: {error}");
            ExitCode::FAILURE
        }
    }
}
