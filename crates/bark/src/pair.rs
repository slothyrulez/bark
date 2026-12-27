//! `bark invite`, `bark join` and `bark unpair`. Only the user pairs machines, so no session has a tool
//! for it.

use std::io::{self, BufRead as _, IsTerminal as _, Read as _, Write as _};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use bark_node::{
    Client, Folders, MachineKey, MachineName, NAME_MAX, PairingCode, Reply, Request, unexpected,
};
use tokio::time::timeout;

use crate::report::{Done, ask, print, slow, unsure};

/// How long to wait for the node, which may still have to start.
const PATIENCE: Duration = Duration::from_secs(10);

/// The node gives up on the other machine before that.
const JOINING: Duration = Duration::from_secs(20);

/// How long a script may take to give the code before `bark join` says that it waits.
const MOMENT: Duration = Duration::from_secs(1);

/// What every code starts with.
const START: &str = "bark1_";

/// More than any code has, in bytes.
const LINE_MAX: u64 = 4096;

/// For a command line that is wrong and has a code in it: it is not repeated.
pub const MISPLACED: &str = "this command does not take a code there. `bark join NAME` asks for it, where NAME is \
     what the other machine is called here";

/// How long every code is, in characters.
const CODE: usize = 94;

/// A shorter part of a broken code gives nothing away, and may be a name, whose letters any error can have.
const PIECE: usize = 8;

/// The code in the command line, wherever that is. Whoever has it can pair, so nothing says it again.
/// Several words if it was broken when it was copied, and none if there is no code.
pub fn given() -> Vec<String> {
    // The first is the path of this program.
    let arguments = std::env::args_os().skip(1);
    let arguments: Vec<_> = arguments
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let words = arguments.iter().flat_map(|it| it.split_whitespace());
    code_in(&words.collect::<Vec<_>>())
}

/// Whether an error has a piece of the code that is in the command line. It may show the code in another
/// way than it was typed, such as with an invisible character escaped, but not how every code starts.
pub fn repeats_code(said: &str) -> bool {
    let parts = given();
    let long = |part: &&String| part.len() >= PIECE;
    !parts.is_empty()
        && (said.contains(START) || parts.iter().filter(long).any(|part| said.contains(part)))
}

/// A name may hold what a code starts with, but it is never as long.
fn code_in(words: &[&str]) -> Vec<String> {
    for (first, word) in words.iter().enumerate() {
        let Some(start) = word.find(START) else {
            continue;
        };
        let mut long = word.len() - start;
        let mut parts = vec![(*word).to_owned()];
        for next in &words[first + 1..] {
            if long >= CODE {
                break;
            }
            long += next.len();
            parts.push((*next).to_owned());
        }
        if long > NAME_MAX {
            return parts;
        }
    }
    Vec::new()
}

#[tokio::main(flavor = "current_thread")]
pub async fn invite(label: MachineName) -> Done {
    let mut node = node().await?;
    let code = match timeout(PATIENCE, node.ask(&Request::Invite(label.clone()))).await {
        Ok(reply) => match reply? {
            Reply::Invited(code) => code,
            other => return Err(said(other)),
        },
        // It takes the code back when this connection ends.
        Err(_) => return Err(slow(PATIENCE).into()),
    };
    let _ = print(&format!(
        "Run this on {label} within 10 minutes, with the name that this machine gets there:\n\n  \
         bark join NAME\n\nIt asks for the code:\n\n  {}\n\n`bark join CODE NAME` works too, but then \
         the code stays in the history of the shell.\nWhoever has the code can pair, once. Ctrl-C \
         takes it back. Waiting...\n",
        code.as_str()
    ))?;
    loop {
        match node.ask(&Request::Invited).await? {
            Reply::NotYet(what) => {
                let _ = print(&format!("Still waiting: {what}.\n"))?;
            }
            Reply::Paired {
                label,
                key,
                is_confirmed,
            } => return paired(&label, key, is_confirmed),
            other => return Err(said(other)),
        }
    }
}

/// With one word, that is the label, and the code is read from the input.
pub fn join(first: Option<String>, second: Option<String>) -> Done {
    let (code, label) = match (first, second) {
        (Some(code), Some(label)) => (Some(code), label),
        (Some(label), None) => (None, label),
        (None, _) => {
            return Err("the name is missing. `bark join NAME` asks for the code, where NAME is what the other \
                machine is called here"
                .into());
        }
    };
    if !code_in(&label.split_whitespace().collect::<Vec<_>>()).is_empty() {
        return Err(MISPLACED.into());
    }
    let label = label.parse()?;
    let code = match code {
        Some(code) => code,
        None => read_code()?,
    };
    join_with(PairingCode::new(code), label)
}

/// One line. Somebody at a terminal is asked for it, or hears that it is waited for. Without a terminal, such
/// as over ssh, that is said only after a moment: a script that gives the code at once hears nothing.
fn read_code() -> Result<String, Box<dyn std::error::Error>> {
    let input = io::stdin().lock();
    let asks = input.is_terminal();
    let (has_read, reads) = mpsc::channel::<()>();
    if asks {
        write!(io::stderr(), "The code: ")?;
    } else if io::stderr().is_terminal() {
        writeln!(io::stderr(), "Reading the code from the input.")?;
    } else {
        thread::spawn(move || {
            if reads.recv_timeout(MOMENT) == Err(RecvTimeoutError::Timeout) {
                let _ = writeln!(io::stderr(), "Reading the code from the input.");
            }
        });
    }
    let mut line = Vec::new();
    input.take(LINE_MAX).read_until(b'\n', &mut line)?;
    drop(has_read);
    if asks && !line.ends_with(b"\n") {
        // The input ended there, so what comes next would stand behind the question.
        writeln!(io::stderr())?;
    }
    // What is no text is no code either, and the node says so.
    let code = String::from_utf8_lossy(&line).trim().to_owned();
    match code.is_empty() {
        true => Err(
            "there was no code in the input. `bark invite` shows it on the other machine".into(),
        ),
        false => Ok(code),
    }
}

#[tokio::main(flavor = "current_thread")]
async fn join_with(code: PairingCode, label: MachineName) -> Done {
    let mut node = node().await?;
    let request = Request::Join { code, label };
    match timeout(JOINING, node.ask(&request)).await {
        Ok(reply) => match reply? {
            Reply::Paired {
                label,
                key,
                is_confirmed,
            } => paired(&label, key, is_confirmed),
            other => Err(said(other)),
        },
        Err(_) => Err(unsure(JOINING).into()),
    }
}

pub fn unpair(label: MachineName) -> Done {
    match ask(&Request::Unpair(label.clone()))? {
        Reply::Unpaired => print(&format!(
            "{label} is not paired any more. Run `bark unpair` there too.\n"
        )),
        other => Err(said(other)),
    }
}

fn paired(label: &MachineName, key: MachineKey, is_confirmed: bool) -> Done {
    let doubt = match is_confirmed {
        true => "",
        false => " It did not say that it stored that too: check with `bark peers` there.",
    };
    print(&format!(
        "Paired with {label}. Its key is {key}, as `bark status` says there.{doubt}\n"
    ))
}

async fn node() -> Result<Client, Box<dyn std::error::Error>> {
    let folders = Folders::locate(|name| std::env::var_os(name))?;
    let program = std::env::current_exe()?;
    Ok(Client::connect_or_start(&folders, &program, PATIENCE).await?)
}

/// Why not, in the node's own words.
fn said(reply: Reply) -> Box<dyn std::error::Error> {
    match reply {
        Reply::Rejected(why) => why.into(),
        other => unexpected(other).into(),
    }
}
