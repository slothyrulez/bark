//! What bark needs in Codex: its entry among the servers there. Codex keeps that entry itself, so this
//! asks `codex` for every change.

#![deny(clippy::disallowed_methods)]

mod setup;
mod wake;

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bark_client::switch::Removed;
use bark_client::{EXTENSION, NOT_INSTALLED, WAKE_NOT_YET, WAKE_OFF, shown};
use clap::{Parser, Subcommand};

use setup::Said;
use wake::Woke;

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
        /// Add bark's server to Codex. bark then also starts a turn in an idle session when mail comes for it, on
        /// your account, unless you have turned that off.
        #[arg(long)]
        write: bool,
        /// Take it out again.
        // All of them by name: clap asks no more for what an option requires once something excludes that.
        #[arg(long, conflicts_with_all = ["write", "wake", "no_wake"])]
        remove: bool,
        /// Turn waking on again after `--no-wake`: bark starts a turn in an idle session when mail comes for it.
        #[arg(long, requires = "write")]
        wake: bool,
        /// Turn that off again. This changes nothing else, and needs no Codex.
        #[arg(long, requires = "write", conflicts_with = "wake")]
        no_wake: bool,
    },
    /// What `bark report` says about Codex. bark asks for it.
    State,
    /// Tell a session that it has mail, if that is turned on. bark asks for it when mail comes.
    Wake {
        /// Only say whether it would. Nothing is started.
        #[arg(long)]
        ask: bool,
        /// The conversation of the session.
        #[arg(long, value_name = "UUID")]
        thread: Option<String>,
    },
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
    let ended = match command {
        Command::Setup {
            write,
            remove,
            wake,
            no_wake,
        } => match (remove, no_wake) {
            // Both also without a bark: whoever deleted the program first still gets its entry out of Codex.
            (true, _) => self::remove(bark.as_deref()),
            (_, true) => setup::turn_off().and_then(done),
            _ => run(bark, write, wake),
        },
        Command::Wake { ask, thread } => {
            wake::wake(thread.as_deref(), ask).map(|woke| match woke {
                Woke::Yes => ExitCode::SUCCESS,
                Woke::Off => WAKE_OFF.into(),
                Woke::Refused => {
                    // Not what Codex wrote about it: that may have anything in it.
                    fails("Codex did not take the line for the session");
                    WAKE_NOT_YET.into()
                }
            })
        }
        Command::State => {
            // Whether the bark that asks is a program at its place is not for a report to judge.
            let bark = bark.or_else(|| beside().ok());
            let said = setup::state(bark.as_deref());
            say(&said, ExitCode::SUCCESS)
        }
    };
    match ended {
        Ok(code) => code,
        Err(error) => {
            fails(error);
            ExitCode::FAILURE
        }
    }
}

fn run(bark: Option<PathBuf>, write: bool, wake: bool) -> Result<ExitCode> {
    let bark = match bark {
        Some(bark) => bark,
        None => beside()?,
    };
    done(setup::setup(write, &bark, wake)?)
}

/// The switch first, whatever becomes of the server: nobody shall have to mend something before bark stops
/// waking. And said at once: Codex may take long to answer, or never does.
fn remove(bark: Option<&Path>) -> Result<ExitCode> {
    let place = setup::place()?;
    let place = place.as_deref();
    let switched = wake::switch(place)?.remove();
    match &switched {
        Ok(Removed::Said(text)) => io::stdout().write_all(text.as_bytes())?,
        Ok(Removed::No(_) | Removed::Nothing) => {}
        Err(error) => fails(error),
    }
    let mut said = setup::remove(bark, place)?;
    match switched {
        Err(_) => said.code = 1,
        // There was something of bark, or something stays. After any other number nobody reads that.
        Ok(Removed::Said(_)) if said.code == NOT_INSTALLED => said.code = 0,
        // A no is nothing of bark. Where there is nothing else either, nobody has to hear of it.
        Ok(Removed::No(text)) if said.code != NOT_INSTALLED => said.text += &text,
        Ok(_) => {}
    }
    say(&said.text, said.code.into())
}

/// What was done is said also when the switch did not change then.
fn done(said: Said) -> Result<ExitCode> {
    let code = say(&said.text, said.code.into())?;
    said.failed.map_or(Ok(code), Err)
}

fn fails(error: impl std::fmt::Display) {
    let _ = writeln!(io::stderr(), "bark: {error}");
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
