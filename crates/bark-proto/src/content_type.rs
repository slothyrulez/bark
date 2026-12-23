use std::fmt;
use std::str::FromStr;

const CONTENT_TYPE_MAX: usize = 64;

/// What the sender says a text is, such as `application/json`. bark does not check that it is
/// true. It is shown to agents, so it holds only the characters a type needs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentType(String);

/// The text is not a content type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error(
    "a content type looks like 'text/plain', in lowercase and with at most {CONTENT_TYPE_MAX} characters"
)]
pub struct ContentTypeError;

impl ContentType {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ContentType {
    type Err = ContentTypeError;

    fn from_str(text: &str) -> Result<Self, ContentTypeError> {
        let part = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| matches!(c, 'a'..='z' | '0'..='9' | '.' | '+' | '-'))
        };
        match text.split_once('/') {
            Some((kind, subtype))
                if text.len() <= CONTENT_TYPE_MAX && part(kind) && part(subtype) =>
            {
                Ok(Self(text.to_owned()))
            }
            _ => Err(ContentTypeError),
        }
    }
}

impl fmt::Display for ContentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
