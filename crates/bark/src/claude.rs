//! Hands over to `bark-claude`, which lies next to bark. And the little that the MCP server has to know about
//! Claude Code.

use std::error::Error;
use std::io::ErrorKind;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio};

use crate::private::Names;

/// Runs it in place of this process. A hook is known by its process, and what Claude Code writes to it and
/// its exit code must arrive as they are.
pub fn run(args: &[&str]) -> Result<ExitCode, Box<dyn Error>> {
    let mut program = program()?;
    let error = program.args(args).exec();
    Err(why(&program, &error).into())
}

/// For a bug report: an update that stopped half way leaves an older or a newer one.
pub fn version() -> String {
    let ran = program().and_then(|mut it| Ok(it.arg("--version").stdin(Stdio::null()).output()?));
    match ran {
        Ok(ran) if ran.status.success() => {
            let said = String::from_utf8_lossy(&ran.stdout);
            let said = said.trim().strip_prefix("bark-claude ");
            crate::private::version(said.unwrap_or("says nothing"))
        }
        Ok(_) => "fails".into(),
        Err(error) if is_missing(&*error) => "missing".into(),
        Err(_) => "does not start".into(),
    }
}

fn is_missing(error: &(dyn Error + 'static)) -> bool {
    let error = error.downcast_ref::<std::io::Error>();
    error.is_some_and(|it| it.kind() == ErrorKind::NotFound)
}

/// For a bug report.
pub fn state(names: &mut Names) -> Vec<String> {
    let ran = program().and_then(|mut it| {
        let ran = it.arg("state").stdin(Stdio::null()).output();
        ran.map_err(|error| why(&it, &error).into())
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
    let beside = |bark: &Path| bark.with_file_name("bark-claude");
    let mut extension = beside(&bark);
    if !extension.exists() {
        // On a Mac, a program that was started through a link is named by the link.
        extension = bark.canonicalize().map_or(extension, |real| beside(&real));
    }
    let mut command = Command::new(extension);
    command.arg("--bark").arg(bark);
    Ok(command)
}

fn why(program: &Command, error: &std::io::Error) -> String {
    let program = Path::new(program.get_program()).display();
    match error.kind() {
        ErrorKind::NotFound => format!(
            "the program `bark-claude` is missing: {program}. It comes with bark and belongs next to it. \
            Install bark again, with the `install.sh` of the same release or with `make install`"
        ),
        _ => format!("{program} does not start: {error}"),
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
