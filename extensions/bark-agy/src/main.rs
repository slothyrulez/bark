//! What bark needs in Antigravity: its entry among the servers there, and a hook that tells a window about
//! unread mail.

mod hook;
mod setup;

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use bark_client::VERSION;
use clap::{Parser, Subcommand};

use setup::Change;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The part of bark that belongs to Antigravity.
#[derive(Parser)]
#[command(version = VERSION.as_str(), arg_required_else_help = true)]
struct Cli {
    /// The bark that Antigravity shall start. Without it, the one next to this program.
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
        // Whatever happens, Antigravity gets an answer that it can read.
        Command::Hook => Ok(hook::answer()),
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
        Ok(said) => {
            let _ = io::stdout().write_all(said.as_bytes());
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "bark: {error}");
            ExitCode::FAILURE
        }
    }
}
