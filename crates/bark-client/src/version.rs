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

/// The number of what bark and an extension expect of each other, as `docs/extensions.md` has it. It goes up when
/// an extension made for the old one would no longer do.
pub const CONTRACT: u32 = 1;

/// How an extension's `setup` ends when it only shows, beside 0 for a plan and 1 for what it cannot do: all that
/// bark needs is there already. Not 2, which a program gives for a command line that it does not know.
pub const NOTHING_TO_DO: u8 = 3;
/// And when its agent program is not on this computer. That is no fault of anything.
pub const NOT_INSTALLED: u8 = 4;

/// How an extension's `wake` ends when its user turned waking off, or when what wakes the others does not run in this
/// session, beside 0 for a session that it woke. bark then asks it no more for that session.
pub const WAKE_OFF: u8 = 3;
/// And when it cannot wake this session for now: it needs something from the session first, or its agent program did
/// not answer it in time. bark asks it again later. Not for one that never wakes: bark would start it again and again.
pub const WAKE_NOT_YET: u8 = 5;

/// What an extension says for `--version` after its name: which one it is, and on a second line that it is an
/// extension of bark, with [`CONTRACT`]. Most programs print their name and a number, and next to bark may lie
/// one of somebody else with such a name. Only the second line tells bark that it may ask more.
pub static EXTENSION: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| format!("{}\nbark extension {CONTRACT}", *VERSION));

/// Whether this is the version of a program, such as `2.1.7`: two or three numbers of at most five digits, with
/// dots between them. Before a release there may be more, as in `0.3.0-rc.1`: after a `-` a word in small
/// letters, and then perhaps a number, at most 20 characters together.
///
/// A bug report shows a version as it is, and what a program prints first is not always one. This is narrow so
/// that the address of a machine does not fit, in neither place.
pub fn is_version(text: &str) -> bool {
    let is_number = |part: &str| {
        (1..=5).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    let is_early = |early: &str| {
        let number = early.trim_start_matches(|it: char| it.is_ascii_lowercase());
        let has_word = number.len() < early.len();
        let has_number = match number.strip_prefix('.') {
            Some(number) => is_number(number),
            None => number.is_empty() || is_number(number),
        };
        has_word && has_number && early.len() <= 20
    };
    let (numbers, early) = match text.split_once('-') {
        Some((numbers, early)) => (numbers, Some(early)),
        None => (text, None),
    };
    let parts = numbers.split('.').count();
    (2..=3).contains(&parts) && numbers.split('.').all(is_number) && early.is_none_or(is_early)
}

/// Whether it has the form of a UUID, of whatever version: 32 hexadecimal digits in five groups. A conversation
/// that an agent program names so goes on as an argument to a program.
pub fn is_uuid(text: &str) -> bool {
    let groups: Vec<_> = text.split('-').collect();
    let lengths = groups.iter().map(|group| group.len());
    lengths.eq([8, 4, 4, 4, 12])
        && groups
            .iter()
            .all(|group| group.bytes().all(|it| it.is_ascii_hexdigit()))
}
