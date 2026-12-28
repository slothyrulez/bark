//! The file of bark that pi loads. It is fixed but for the path of bark.

use bark_client::setup::Texts;

pub const TEXTS: Texts = Texts(&[
    include_str!("bark.js"),
    include_str!("bark-2.js"),
    include_str!("bark-1.js"),
]);
