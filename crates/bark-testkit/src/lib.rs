//! Shared fixtures for the tests of every crate.

pub mod clock;
pub mod network;
pub mod nodes;
pub mod process;
pub mod reference;
pub mod syncs;
pub mod terminal;
pub mod wait;

/// The folder of the repository whose tests run. Not from `env!`: working copies that share a target folder run
/// each other's tests, and those would look in the other one.
pub fn repository() -> std::path::PathBuf {
    let own = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo says it to each test");
    std::path::Path::new(&own).join("../..")
}
