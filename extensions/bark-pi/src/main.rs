//! What bark needs in pi: one file, which pi loads by itself, and no entry of bark among the servers there.

#![deny(clippy::disallowed_methods)]

mod loads;
mod script;
mod setup;
mod wait;

use std::error::Error;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use bark_client::setup::{Change, named_or_beside};
use bark_client::{EXTENSION, Unread, says_unread};
use clap::{Parser, Subcommand};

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
        /// Wait for no mail. Say to the node that nothing wakes this window any more, as long as this runs.
        #[arg(long)]
        gave_up: bool,
    },
    /// Say what waits for a session of pi, before a prompt of its user. bark's file in pi starts it.
    Unread {
        /// The process of pi.
        #[arg(long, value_name = "PID")]
        session: i32,
        /// The id of pi's session.
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
    },
    /// Say with 3 that waking is turned off. Anything else is a no: bark wakes no window of pi with this, because `wait`
    /// does. bark asks for it.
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
        // It does nothing else, so neither pi nor a bark has to be there.
        Command::Setup { no_wake: true, .. } => setup::switch()
            .map_err(Into::into)
            .and_then(|switch| Ok(say((switch.turn_off()?, 0)))),
        Command::Setup {
            write,
            remove,
            wake,
            ..
        } => {
            let done = setup::setup(Change::of(write, remove, wake), bark.as_deref());
            done.map(say).map_err(Into::into)
        }
        Command::Wait {
            session,
            conversation,
            gave_up,
        } => named_or_beside(bark.as_deref())
            .map_err(Into::into)
            .and_then(|bark| wait::wait(bark.as_ref(), session, conversation, gave_up)),
        Command::Unread {
            session,
            conversation,
        } => says_unread(session, conversation, Unread::as_typed),
        Command::Wake { ask: _ } => setup::switch().map_err(Into::into).and_then(|switch| {
            switch.wakes_elsewhere("a window of pi is woken by `bark-pi wait`, not by this")
        }),
    };
    ended.unwrap_or_else(|error| {
        let _ = writeln!(io::stderr(), "bark: {error}");
        ExitCode::FAILURE
    })
}
