//! Hands over to an extension: the program `bark-<agent>` that lies next to bark and knows one agent program.
//! Only there. A program of that name somewhere on the `PATH` is not bark's.

use std::error::Error;
use std::io::ErrorKind;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, ExitCode, Output, Stdio};

use crate::private::Names;

/// Runs it in place of this process. A hook is known by its process, and what the agent program writes to it
/// and its exit code must arrive as they are.
pub fn run(name: &str, args: &[&str]) -> Result<ExitCode, Box<dyn Error>> {
    let mut program = program(name)?;
    let error = program.args(args).exec();
    Err(why(name, &program, &error).into())
}

/// For a bug report: an update that stopped half way leaves an older or a newer one.
pub fn version(name: &str) -> String {
    match ask(name, "--version") {
        Ok(ran) if ran.status.success() => {
            let said = String::from_utf8_lossy(&ran.stdout);
            let said = said.trim().strip_prefix(&format!("bark-{name} "));
            crate::private::version(said.unwrap_or("says nothing"))
        }
        Ok(_) => "fails".into(),
        Err((ErrorKind::NotFound, _)) => "missing".into(),
        Err(_) => "does not start".into(),
    }
}

/// For a bug report.
pub fn state(name: &str, names: &mut Names) -> Vec<String> {
    match ask(name, "state") {
        Ok(ran) if !ran.status.success() => vec![format!("bark-{name} failed.")],
        Ok(ran) => {
            let said = String::from_utf8_lossy(&ran.stdout);
            said.lines().map(|line| names.text(line)).collect()
        }
        Err((_, why)) => vec![names.text(&why)],
    }
}

/// What it prints for one argument, or why it did not run.
fn ask(name: &str, argument: &str) -> Result<Output, (ErrorKind, String)> {
    let mut program = program(name).map_err(|error| (error.kind(), error.to_string()))?;
    let ran = program.arg(argument).stdin(Stdio::null()).output();
    ran.map_err(|error| (error.kind(), why(name, &program, &error)))
}

/// The extension for this agent, with the bark that starts it as its first argument: the agent program gets
/// that path, and it starts the node.
pub fn program(name: &str) -> std::io::Result<Command> {
    let bark = std::env::current_exe()?;
    let beside = |bark: &Path| bark.with_file_name(format!("bark-{name}"));
    let mut extension = beside(&bark);
    if !extension.exists() {
        // On a Mac, a program that was started through a link is named by the link.
        extension = bark.canonicalize().map_or(extension, |real| beside(&real));
    }
    let mut command = Command::new(extension);
    command.arg("--bark").arg(bark);
    Ok(command)
}

fn why(name: &str, program: &Command, error: &std::io::Error) -> String {
    let program = Path::new(program.get_program()).display();
    match error.kind() {
        ErrorKind::NotFound => format!(
            "the program `bark-{name}` is missing: {program}. It comes with bark and belongs next to it. \
            Install bark again, with the `install.sh` of the same release or with `make install`"
        ),
        _ => format!("{program} does not start: {error}"),
    }
}
