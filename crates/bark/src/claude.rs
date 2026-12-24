//! Hands over to `bark-claude`, which lies next to bark. And the little that the MCP server has to know about
//! Claude Code.

use std::error::Error;
use std::io::ErrorKind;
use std::os::unix::process::CommandExt as _;
use std::process::{Command, ExitCode, Stdio};

use crate::private::Names;

/// Runs it in place of this process. A hook is known by its process, and what Claude Code writes to it and
/// its exit code must arrive as they are.
pub fn run(args: &[&str]) -> Result<ExitCode, Box<dyn Error>> {
    let error = program()?.args(args).exec();
    Err(why(&error).into())
}

/// For a bug report.
pub fn state(names: &mut Names) -> Vec<String> {
    let ran = program().and_then(|mut it| {
        let ran = it.arg("state").stdin(Stdio::null()).output();
        ran.map_err(|error| why(&error).into())
    });
    match ran {
        Ok(ran) if !ran.status.success() => vec!["bark-claude failed.".into()],
        Ok(ran) => {
            let said = String::from_utf8_lossy(&ran.stdout);
            said.lines().map(|line| names.text(line)).collect()
        }
        Err(error) => vec![names.text(&error.to_string())],
    }
}

fn program() -> Result<Command, Box<dyn Error>> {
    let bark = std::env::current_exe()?;
    let mut command = Command::new(bark.with_file_name("bark-claude"));
    command.arg("--bark").arg(bark);
    Ok(command)
}

fn why(error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => {
            "the program `bark-claude` is missing. It belongs next to `bark`: install bark again"
                .into()
        }
        _ => format!("`bark-claude` does not start: {error}"),
    }
}

/// Whether somebody uses this session, and not `claude -p`.
pub fn is_interactive() -> bool {
    std::env::var_os("CLAUDE_CODE_ENTRYPOINT").is_some_and(|entry| entry == "cli")
}

/// Claude Code tells it to hooks and MCP servers. `claude --resume` goes on with the same one.
pub fn conversation() -> Option<String> {
    std::env::var("CLAUDE_CODE_SESSION_ID").ok()
}
