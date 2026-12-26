//! What bark needs in Codex: its entry among the servers there. Codex keeps that entry itself, so this
//! asks `codex` for every change.

mod setup;

use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use bark_client::{EXTENSION, NOT_INSTALLED, NOTHING_TO_DO, shown};
use clap::{Parser, Subcommand};

use setup::Removed;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The part of bark that belongs to Codex.
#[derive(Parser)]
#[command(version = EXTENSION.as_str(), arg_required_else_help = true)]
struct Cli {
    /// The bark that Codex shall start, with its full path. Without it, the one next to this program.
    #[arg(long, value_name = "PATH", global = true)]
    bark: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what bark needs in Codex, and add it only when asked.
    Setup {
        /// Add bark's server to Codex.
        #[arg(long)]
        write: bool,
        /// Take it out again.
        #[arg(long, conflicts_with = "write")]
        remove: bool,
    },
    /// What `bark report` says about Codex. bark asks for it.
    State,
}

fn main() -> ExitCode {
    let Cli { bark, command } = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            // Not clap's 2, as in the part for Claude Code: what starts this may take 2 for something else.
            return ExitCode::from(u8::from(error.use_stderr()));
        }
    };
    let done = match command {
        Command::Setup { write, remove } => run(bark, write, remove),
        Command::State => {
            // Whether the bark that asks is a program at its place is not for a report to judge.
            let bark = bark.or_else(|| beside().ok());
            let said = setup::state(bark.as_deref());
            say(&said, ExitCode::SUCCESS)
        }
    };
    match done {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(io::stderr(), "bark: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(bark: Option<PathBuf>, write: bool, remove: bool) -> Result<ExitCode> {
    if remove {
        // Also without a bark: whoever deleted the program first still gets its entry out of Codex.
        return match setup::remove(bark.as_deref())? {
            Removed::Said(text) => say(&text, ExitCode::SUCCESS),
            Removed::NoCodex(text) => say(&text, NOT_INSTALLED.into()),
        };
    }
    let bark = match bark {
        Some(bark) => bark,
        None => beside()?,
    };
    // How it ends when it only shows tells bark what writing would do.
    match setup::setup(write, &bark) {
        Ok(said) if said.same && !write => say(&said.text, NOTHING_TO_DO.into()),
        Ok(said) => say(&said.text, ExitCode::SUCCESS),
        // Not "is not installed": somebody may reach theirs in another way, and then `--write` fails as well.
        Err(error) if !write && error.is::<setup::NotInstalled>() => say(
            "bark finds no Codex: `codex` is not on the PATH.\n",
            NOT_INSTALLED.into(),
        ),
        Err(error) => Err(error),
    }
}

fn say(text: &str, code: ExitCode) -> Result<ExitCode> {
    io::stdout().write_all(text.as_bytes())?;
    Ok(code)
}

/// The bark that lies next to this program, where the installer puts both.
fn beside() -> Result<PathBuf> {
    let own = std::env::current_exe()?;
    let mut bark = own.with_file_name("bark");
    if !setup::runs(&bark) {
        // On a Mac, a program that was started through a link is named by the link.
        bark = own
            .canonicalize()
            .map_or(bark, |real| real.with_file_name("bark"));
    }
    // A folder of that name is no bark, nor a file that cannot be run.
    if setup::runs(&bark) {
        return Ok(bark);
    }
    let missing = shown::path(&bark);
    Err(
        format!("there is no bark next to this program: {missing}. Name yours with `--bark`")
            .into(),
    )
}
