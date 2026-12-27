//! What bark needs in OpenCode: a plugin of two files, which OpenCode loads by itself, and no entry of bark among the
//! servers there.

#![deny(clippy::disallowed_methods)]

mod settings;
mod setup;

use std::error::Error;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bark_client::session;
use bark_client::setup::named_or_beside;
use bark_client::switch::Waking;
use bark_client::{EXTENSION, News, WAKE_OFF, Waits, waits};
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
    /// Say which tools bark has. bark's plugin in OpenCode asks for it.
    Tools,
    /// Be one session of OpenCode for bark: have its mailbox, call bark's tools and wait for its mail. bark's plugin in
    /// OpenCode starts it, and says what to do in lines.
    Session,
    /// Wait for mail for an idle session of OpenCode, if waking is turned on. `session` starts it.
    Wait {
        /// The process of `session`.
        #[arg(long, value_name = "PID")]
        session: i32,
        /// The id of the session in OpenCode.
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
        /// Wait for no mail. Say to the node that nothing wakes this session any more, as long as this runs.
        #[arg(long)]
        gave_up: bool,
    },
    /// Say with 3 that waking is turned off, or that nothing wakes this session. Anything else is a no: bark wakes no session of OpenCode with this, because
    /// its plugin there does. bark asks for it.
    Wake {
        /// Only ask. Without it nothing else happens either.
        #[arg(long)]
        ask: bool,
    },
}

/// What OpenCode calls itself towards a server.
const CLIENT: &str = "opencode";

fn wait(
    bark: Option<&Path>,
    session: i32,
    conversation: Option<String>,
    gave_up: bool,
) -> Result<ExitCode, Box<dyn Error>> {
    let its = Waits {
        switch: setup::switch()?,
        session,
        conversation,
        gave_up,
        // OpenCode gives it to the model as a message of the user.
        line: News::as_typed,
    };
    waits(named_or_beside(bark)?.as_ref(), its)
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
        Command::Tools => named_or_beside(bark.as_deref())
            .map_err(Into::into)
            .and_then(|bark| Ok(say((session::tools(bark.as_ref())? + "\n", 0)))),
        Command::Session => named_or_beside(bark.as_deref())
            .map_err(Into::into)
            .and_then(|bark| session::session(bark.as_ref(), CLIENT))
            .map(|()| ExitCode::SUCCESS),
        Command::Wait {
            session,
            conversation,
            gave_up,
        } => wait(bark.as_deref(), session, conversation, gave_up),
        Command::Wake { .. } if session::is_never_woken() => Ok(WAKE_OFF.into()),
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
