//! Shared fixtures for the tests of every crate.

pub mod network;
pub mod nodes;
pub mod process;
pub mod wait;

/// The folder of the repository whose tests run. Not from `env!`: a cache of builds may hand over a test that
/// was built in another working copy, and it would look there.
pub fn repository() -> std::path::PathBuf {
    let own = std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo says it to each test");
    std::path::Path::new(&own).join("../..")
}
