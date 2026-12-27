//! Waits for mail for a window of pi that is idle. bark's file in pi starts it.

use std::error::Error;
use std::path::Path;
use std::process::ExitCode;

use bark_client::{News, Waits, waits};

use crate::setup;

pub fn wait(
    bark: &Path,
    session: i32,
    conversation: Option<String>,
    gave_up: bool,
) -> Result<ExitCode, Box<dyn Error>> {
    let its = Waits {
        switch: setup::switch()?,
        session,
        conversation,
        gave_up,
        line: News::as_typed,
    };
    waits(bark, its)
}
