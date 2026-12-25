use std::process::{Command, Output};

use bark_testkit::process::run;

fn bark(args: &[&str]) -> Output {
    run(Command::new(env!("CARGO_BIN_EXE_bark")).args(args))
}

#[test]
fn version_names_the_program_and_its_version() {
    let ran = bark(&["--version"]);
    assert!(ran.status.success());
    // With the commit, if whoever built it named one.
    let version = env!("CARGO_PKG_VERSION");
    let own = match option_env!("BARK_COMMIT") {
        None | Some("") => version.to_owned(),
        Some(commit) => format!("{version} ({commit})"),
    };
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        format!("bark {own}\n")
    );
}

/// Not with 2, which means something else to Claude Code when bark runs as a hook.
#[test]
fn an_unknown_argument_is_refused() {
    let ran = bark(&["--no-such-option"]);
    assert_eq!(ran.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&ran.stderr).contains("--no-such-option"));
}

#[cfg(target_os = "macos")]
#[test]
fn a_mac_cannot_run_the_node_as_a_service_yet() {
    for args in [&["service"][..], &["service", "--write"]] {
        let ran = bark(args);
        assert_eq!(ran.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&ran.stderr).contains("on a Mac"));
    }
}
