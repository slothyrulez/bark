//! What bark needs in pi: one file, which pi loads by itself, and no entry of bark among the servers there.

#![deny(clippy::disallowed_methods)]

mod loads;
mod script;
mod setup;
mod wait;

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
        /// Add bark's file to pi. bark then also starts a turn in an idle window when mail comes for it, on your
        /// account, unless you have turned that off.
        #[arg(long)]
        write: bool,
        /// Take it out again.
        // All of them by name: clap asks no more for what an option requires once something excludes that.
        #[arg(long, conflicts_with_all = ["write", "wake", "no_wake"])]
        remove: bool,
        /// Turn waking on again after `--no-wake`: bark starts a turn in an idle window when mail comes for it.
        #[arg(long, requires = "write")]
        wake: bool,
        /// Turn that off again. This changes nothing else, and needs no pi.
        #[arg(long, requires = "write", conflicts_with = "wake")]
        no_wake: bool,
    },
    /// What `bark report` says about pi. bark asks for it.
    State,
    /// Wait for mail for an idle window of pi, if waking is turned on. bark's file in pi starts it.
    Wait {
        /// The process of pi.
        #[arg(long, value_name = "PID")]
        session: i32,
        /// The id of pi's session.
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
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
        Command::Setup { no_wake: true, .. } => setup::turn_off(),
        Command::Setup {
            write,
            remove,
            wake,
            ..
        } => {
            let change = match (write, remove) {
                (true, _) => Change::Write { wake },
                (_, true) => Change::Remove,
                _ => Change::Show,
            };
            setup::setup(change, bark.as_deref())
        }
        Command::Wait {
            session,
            conversation,
        } => {
            let waited = setup::named_or_beside(bark.as_deref())
                .map_err(Into::into)
                .and_then(|bark| wait::wait(bark.as_ref(), session, conversation));
            return waited.unwrap_or_else(|error| {
                let _ = writeln!(io::stderr(), "bark: {error}");
                ExitCode::FAILURE
            });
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
