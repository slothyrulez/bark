//! Every extension brings along what this crate depends on, and no other part of bark.

use std::fs;
use std::path::Path;
use std::process::Command;

/// What Cargo would build for these packages, for any system, each line in this form.
fn tree(packages: &[String], form: &str) -> String {
    let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
    let mut tree = Command::new(cargo);
    tree.arg("tree");
    for package in packages {
        tree.args(["--package", package]);
    }
    tree.args(["--edges", "normal,build", "--target", "all"]);
    tree.args(["--prefix", "none", "--format", form, "--no-dedupe"]);
    // Not offline: for every target, Cargo also wants crates that no build here has fetched.
    let ran = tree.arg("--locked").output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    String::from_utf8(ran.stdout).unwrap()
}

#[test]
fn it_brings_along_neither_the_node_nor_the_database_nor_the_network() {
    let tree = tree(&["bark-client".into()], "{lib}");
    let of_bark = |it: &&str| it.starts_with("bark");
    let mut ours: Vec<_> = tree.lines().filter(of_bark).collect();
    ours.sort_unstable();
    ours.dedup();
    assert_eq!(ours, ["bark_client", "bark_proto"], "{tree}");
    for heavy in ["turso", "iroh", "rustls", "rmcp"] {
        assert!(!tree.lines().any(|it| it == heavy), "{heavy} in\n{tree}");
    }
}

/// For every folder in `extensions/`, so a new one needs no test of its own. Cargo starts once for all.
#[test]
fn an_extension_uses_no_part_of_bark_but_this_library() {
    // Not from `env!`: working copies that share a target folder run each other's tests.
    let own = std::env::var_os("CARGO_MANIFEST_DIR").unwrap();
    let folders = fs::read_dir(Path::new(&own).join("../../extensions")).unwrap();
    let names = folders.map(|folder| folder.unwrap().file_name().into_string().unwrap());
    let mut extensions: Vec<_> = names.collect();
    extensions.sort_unstable();
    assert!(extensions.len() >= 2, "{extensions:?}");

    // One tree for each, with its own name first and an empty line before the next.
    let trees = tree(&extensions, "{p}");
    let mut seen = Vec::new();
    for tree in trees.split("\n\n") {
        let names = tree
            .lines()
            .filter_map(|line| Some(line.split_once(" v")?.0));
        let mut ours: Vec<_> = names.filter(|name| name.contains("bark")).collect();
        let extension = ours[0];
        ours.sort_unstable();
        ours.dedup();
        let mut allowed = ["bark-client", "bark-proto", extension];
        allowed.sort_unstable();
        assert_eq!(ours, allowed, "{tree}");
        seen.push(extension);
    }
    seen.sort_unstable();
    assert_eq!(seen, extensions, "{trees}");
}
