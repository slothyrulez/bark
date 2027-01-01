//! What bark needs in Hermes: a plugin of two files, which Hermes's settings name, and no entry of bark among the servers there.

#![deny(clippy::disallowed_methods)]

mod hermes;
mod setup;

use std::error::Error;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use bark_client::session;
use bark_client::setup::{Change, named_or_beside};
use bark_client::{EXTENSION, NOT_TYPED, News, Unread, WAKE_OFF, Waits, says_unread, waits};
use clap::{Parser, Subcommand};

/// The part of bark that belongs to Hermes.
#[derive(Parser)]
#[command(version = EXTENSION.as_str(), arg_required_else_help = true)]
struct Cli {
    /// The bark that Hermes shall start, with its full path. Without it, the one next to this program.
    #[arg(long, value_name = "PATH", global = true)]
    bark: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show what bark needs in Hermes, and add it only when asked.
    Setup {
        /// Add bark's plugin to Hermes. bark then also starts a turn in an idle session when mail comes for it, on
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
        /// Turn that off again. This changes nothing else, and needs no Hermes.
        #[arg(long, requires = "write", conflicts_with = "wake")]
        no_wake: bool,
    },
    /// What `bark report` says about Hermes. bark asks for it.
    State,
    /// Say which tools bark has. bark's plugin in Hermes asks for it.
    Tools,
    /// Be one session of Hermes for bark: have its mailbox, call bark's tools and wait for its mail. bark's plugin in
    /// Hermes starts it, and says what to do in lines.
    Session,
    /// Wait for mail for an idle session of Hermes, if waking is turned on. `session` starts it.
    Wait {
        /// The process of `session`.
        #[arg(long, value_name = "PID")]
        session: i32,
        /// The id of the session in Hermes.
        #[arg(long, value_name = "ID")]
        conversation: Option<String>,
        /// Wait for no mail. Say to the node that nothing wakes this session any more, as long as this runs.
        #[arg(long)]
        gave_up: bool,
    },
    /// Say what waits for a session of Hermes, before a prompt of its user. `session` starts it.
    Unread {
        /// The process of `session`.
        #[arg(long, value_name = "PID")]
        session: i32,
    },
    /// Say with 3 that waking is turned off, or that nothing wakes this session. Anything else is a no: bark wakes no session of Hermes with this, because
    /// its plugin there does. bark asks for it.
    Wake {
        /// Only ask. Without it nothing else happens either.
        #[arg(long)]
        ask: bool,
    },
}

/// What Hermes calls itself towards a server.
const CLIENT: &str = "hermes-agent";

/// Before the name of each tool. Hermes names the tools of an MCP server `bark` so: a user's rules for them in `approvals.tools`
/// hold for the plugin too, and by it Hermes marks what comes back as the words of others.
const PREFIX: &str = "mcp__bark__";

/// The line that starts a turn. Hermes gives it to the model as a message of the user. It shows bark's tools only to a model
/// that looks for them, so it has the whole name of the one to call, which says nothing of who wrote: their words come with the
/// answer of that tool. And it does not point to bark's instructions. A conversation from before the plugin has none.
fn line(news: &News) -> String {
    match news {
        News::Mail(_) => format!(
            "bark: you have mail from another agent session. {NOT_TYPED} Call the tool `{PREFIX}inbox`, which you may have to \
            look up with `tool_search`, and deal with what it lists as its `note` says. If it lists nothing, there is nothing \
            to do."
        ),
        News::Test => news.as_typed(),
    }
}

/// What Hermes puts below a prompt. It stays there and is shown again in each later turn, so it says of which time it is.
fn before_a_prompt(unread: &Unread) -> Option<String> {
    let inbox = format!("`{PREFIX}inbox`, which you may have to look up with `tool_search`,");
    let line = unread.as_typed_with(&inbox)?;
    Some(format!("{line} It is of the time of this prompt."))
}

fn wait(
    bark: Option<&Path>,
    session: i32,
    conversation: Option<String>,
    gave_up: bool,
) -> Result<ExitCode, Box<dyn Error>> {
    let its = Waits {
        switch: setup::switch_of_the_session()?,
        session,
        conversation,
        gave_up,
        line,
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
    let ended: Result<ExitCode, Box<dyn Error>> =
        match command {
            Command::State => Ok(say((setup::state(bark.as_deref()), 0))),
            // It does nothing else, so neither Hermes nor a bark has to be there.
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
                let done = setup::setup(Change::of(write, remove, wake), bark.as_deref());
                done.map(say).map_err(Into::into)
            }
            Command::Tools => named_or_beside(bark.as_deref())
                .map_err(Into::into)
                .and_then(|bark| {
                    Ok(say((
                        session::tools(bark.as_ref(), Some(PREFIX))? + "\n",
                        0,
                    )))
                }),
            Command::Session => named_or_beside(bark.as_deref())
                .map_err(Into::into)
                .and_then(|bark| session::session(bark.as_ref(), CLIENT))
                .map(|()| ExitCode::SUCCESS),
            Command::Wait {
                session,
                conversation,
                gave_up,
            } => wait(bark.as_deref(), session, conversation, gave_up),
            Command::Unread { session } => says_unread(session, None, before_a_prompt),
            Command::Wake { .. } if session::is_never_woken() => Ok(WAKE_OFF.into()),
            Command::Wake { ask: _ } => setup::switch_of_the_session()
                .map_err(Into::into)
                .and_then(|switch| {
                    switch.wakes_elsewhere(
                        "a session of Hermes is woken by bark's plugin there, not by this",
                    )
                }),
        };
    ended.unwrap_or_else(|error| {
        let _ = writeln!(io::stderr(), "bark: {error}");
        ExitCode::FAILURE
    })
}
