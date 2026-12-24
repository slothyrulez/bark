//! Which bark this is.

/// Such as `0.1.0 (1a2b3c4)`. Whoever builds bark names the commit in `BARK_COMMIT`, as `make install`
/// does.
pub static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("BARK_COMMIT") {
        None | Some("") => version.into(),
        Some(commit) => format!("{version} ({commit})"),
    }
});
