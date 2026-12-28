//! What an extension may use of bark.

use std::process::Command;

#[test]
fn it_uses_no_part_of_bark_but_the_library_for_extensions() {
    let cargo = std::env::var_os("CARGO").unwrap_or("cargo".into());
    let mut tree = Command::new(cargo);
    tree.args(["tree", "--package", "bark-opencode", "--target", "all"]);
    tree.args(["--edges", "normal,build", "--no-dedupe"]);
    tree.args([
        "--prefix", "none", "--format", "{p}",
        // Not offline: for every target, Cargo also wants crates that no build here has fetched.
        "--locked",
    ]);
    let ran = tree.output().unwrap();
    assert!(ran.status.success(), "{ran:?}");
    let tree = String::from_utf8(ran.stdout).unwrap();
    let ours = tree.lines().filter_map(|line| {
        let (name, _) = line.split_once(" v")?;
        name.contains("bark").then_some(name)
    });
    let mut ours: Vec<_> = ours.collect();
    ours.sort_unstable();
    ours.dedup();
    assert_eq!(
        ours,
        ["bark-client", "bark-opencode", "bark-proto"],
        "{tree}"
    );
}
