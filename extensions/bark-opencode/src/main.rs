//! What bark needs in OpenCode: a plugin of two files, which OpenCode loads by itself, and no entry of bark among the
//! servers there.

#![deny(clippy::disallowed_methods)]

mod settings;
mod setup;

use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use bark_client::switch::Waking;
use bark_client::{EXTENSION, WAKE_OFF};
use clap::{Parser, Subcommand};

use setup::Change;

/// The part of bark that belongs to OpenCode.
#[derive(Parser)]
#[command(version = EXTENSION.as_str(), arg_required_else_help = true)]
struct Cli {
    /// The bark that OpenCode shall start, with its full path. Without it, the one next to this program.
    #[arg(long, value_name = "PATH", global = true)]
    bark: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what bark needs in OpenCode, and add it only when asked.
    Setup {
        /// Add bark's plugin to OpenCode. bark then also starts a turn in an idle session when mail comes for it, on
        /// your account, unless you have turned that off.
        #[arg(long)]
        write: bool,
        /// Take it out again.
        // All of them by name: clap asks no more for what an option requires once something excludes that.
        #[arg(long, conflicts_with_all = ["write", "wake", "no_wake"])]
        remove: bool,
        /// Show the files of the plugin whole, as `--write` writes them, and change nothing.
        #[arg(long, conflicts_with_all = ["write", "remove", "wake", "no_wake"])]
        files: bool,
        /// Turn waking on again after `--no-wake`: bark starts a turn in an idle session when mail comes for it.
        #[arg(long, requires = "write")]
        wake: bool,
        /// Turn that off again. This changes nothing else, and needs no OpenCode.
        #[arg(long, requires = "write", conflicts_with = "wake")]
        no_wake: bool,
    },
    /// What `bark report` says about OpenCode. bark asks for it.
    State,
    /// Say with 3 that waking is turned off. Anything else is a no: bark wakes no session of OpenCode with this, because
    /// its plugin there does. bark asks for it.
    Wake {
        /// Only ask. Without it nothing else happens either.
        #[arg(long)]
        ask: bool,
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
    // `setup` alone says with how it ends what `--write` would do.
    let say = |(said, code): (String, u8)| {
        let _ = io::stdout().write_all(said.as_bytes());
        ExitCode::from(code)
    };
    let ended: Result<ExitCode, Box<dyn Error>> = match command {
        Command::State => Ok(say((setup::state(bark.as_deref()), 0))),
        // It does nothing else, so neither OpenCode nor a bark has to be there.
        Command::Setup { no_wake: true, .. } => setup::switch()
            .map_err(Into::into)
            .and_then(|switch| Ok(say((switch.turn_off()?, 0)))),
        Command::Setup { files: true, .. } => {
            setup::files(bark.as_deref()).map(say).map_err(Into::into)
        }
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
            let done = setup::setup(change, bark.as_deref());
            done.map(say).map_err(Into::into)
        }
        Command::Wake { ask: _ } => {
            setup::switch()
                .map_err(Into::into)
                .and_then(|switch| match switch.stands() {
                    Waking::On => Err(
                        "a session of OpenCode is woken by bark's plugin there, not by this".into(),
                    ),
                    _ => Ok(WAKE_OFF.into()),
                })
        }
    };
    ended.unwrap_or_else(|error| {
        let _ = writeln!(io::stderr(), "bark: {error}");
        ExitCode::FAILURE
    })
}
