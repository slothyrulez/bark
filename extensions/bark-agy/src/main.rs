//! What bark needs in Antigravity: its entry among the servers there, and a hook that tells a window about
//! unread mail.

#![deny(clippy::disallowed_methods)]

mod hook;
mod rule;
mod setup;
mod wake;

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
        /// Add bark's server, its hook and its rule for received files to Antigravity.
        #[arg(long)]
        write: bool,
        /// Take them out again.
        // All of them by name: clap asks no more for what an option requires once something excludes that.
        #[arg(long, conflicts_with_all = ["write", "wake", "no_wake"])]
        remove: bool,
        /// Have bark start a turn in an idle window when mail comes for it, on your account. Off without it.
        #[arg(long, requires = "write")]
        wake: bool,
        /// Turn that off again. This changes nothing else, and needs no Antigravity.
        #[arg(long, requires = "write", conflicts_with = "wake")]
        no_wake: bool,
    },
    /// What Antigravity runs before a model call: it tells a window about unread mail.
    Hook,
    /// What `bark report` says about Antigravity. bark asks for it.
    State,
    /// Say in a word whether windows can read the files that other agents sent. `bark status` asks for it.
    Reads,
    /// Tell bark how to reach a window. Its agent runs this when bark's hook asks for it.
    Here,
    /// Tell a window that it has mail, if that is turned on. bark asks for it when mail comes.
    Wake {
        /// Only say whether it would. Nothing is started.
        #[arg(long)]
        ask: bool,
    },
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
        Command::Reads => {
            let word = setup::reads().map_or("", |reads| reads.word());
            Ok((format!("{word}\n"), 0))
        }
        Command::Here => wake::here().map(|said| (said.into(), 0)),
        Command::Wake { ask } => wake::wake(ask).map(|code| (String::new(), code)),
        Command::Setup {
            write,
            remove,
            wake,
            no_wake,
        } => {
            let change = match (write, remove) {
                (true, _) if wake => Change::WriteAndWake,
                (true, _) if no_wake => Change::NoWake,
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
