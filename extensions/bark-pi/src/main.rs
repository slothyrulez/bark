//! What bark needs in pi: one file, which pi loads by itself, and no entry of bark among the servers there.

#![deny(clippy::disallowed_methods)]

mod loads;
mod script;
mod setup;

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use bark_client::EXTENSION;
use clap::{Parser, Subcommand};

use setup::Change;

/// The part of bark that belongs to pi.
#[derive(Parser)]
#[command(version = EXTENSION.as_str(), arg_required_else_help = true)]
struct Cli {
    /// The bark that pi shall start, with its full path. Without it, the one next to this program.
    #[arg(long, value_name = "PATH", global = true)]
    bark: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what bark needs in pi, and add it only when asked.
    Setup {
        /// Add bark's file to pi.
        #[arg(long)]
        write: bool,
        /// Take it out again.
        #[arg(long, conflicts_with = "write")]
        remove: bool,
    },
    /// What `bark report` says about pi. bark asks for it.
    State,
}

fn main() -> ExitCode {
    let Cli { bark, command } = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            // Not clap's 2, as in the other parts: what starts this may take 2 for something else.
            return ExitCode::from(u8::from(error.use_stderr()));
        }
    };
    let said = match command {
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
