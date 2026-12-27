//! The file of bark that pi loads. It is fixed but for the path of bark.

use bark_client::setup::Texts;

/// Each text that a bark has written, the one of now first. When it changes, the old one goes to the end of this
/// list: a bark that did not know it any more would leave its own file behind, and take it for somebody else's.
pub const TEXTS: Texts = Texts(&[
    include_str!("bark.js"),
    include_str!("bark-2.js"),
    include_str!("bark-1.js"),
]);

/// Longer than any of these with any path is: then it is not bark's.
pub const LONGEST: u64 = 64 * 1024;
