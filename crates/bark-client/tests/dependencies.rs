//! Every extension brings along what this crate depends on.

use std::process::Command;

#[test]
fn it_brings_along_neither_the_node_nor_the_database_nor_the_network() {
    let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
    let ran = Command::new(cargo)
        .args([
            "tree",
            "--package",
            "bark-client",
            "--edges",
            "normal,build",
            "--target",
            "all",
        ])
        .args([
            "--prefix",
            "none",
            "--format",
            "{lib}",
            "--no-dedupe",
            // Not offline: for every target, Cargo also wants crates that no build here has fetched.
            "--locked",
        ])
        .output()
        .unwrap();
    assert!(ran.status.success(), "{ran:?}");
    let tree = String::from_utf8(ran.stdout).unwrap();
    let of_bark = |it: &&str| it.starts_with("bark");
    let mut ours: Vec<_> = tree.lines().filter(of_bark).collect();
    ours.sort_unstable();
    ours.dedup();
    assert_eq!(ours, ["bark_client", "bark_proto"], "{tree}");
    for heavy in ["turso", "iroh", "rustls", "rmcp"] {
        assert!(!tree.lines().any(|it| it == heavy), "{heavy} in\n{tree}");
    }
}
