use std::fmt;
use std::str::FromStr;

/// The most characters a name may have.
pub const NAME_MAX: usize = 64;

/// Why a text is not a name. Only plain characters are printed as they are, so an error is safe to
/// show.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("a name cannot be empty")]
    Empty,
    #[error("a name has at most {NAME_MAX} characters")]
    TooLong,
    #[error("a name starts with a lowercase letter or a digit, not {}", plain(*.0))]
    Start(char),
    #[error("a name holds lowercase letters, digits, '-', '_' and '.', not {}", plain(*.0))]
    Character(char),
}

fn plain(c: char) -> String {
    if c.is_ascii_graphic() {
        format!("{c:?}")
    } else {
        format!("U+{:04X}", u32::from(c))
    }
}

/// Lists what is allowed, not what is forbidden: no invisible or look-alike character can slip
/// through, and no two names differ only in case.
fn check(text: &str) -> Result<(), NameError> {
    let first = text.chars().next().ok_or(NameError::Empty)?;
    let alphanumeric = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    if !alphanumeric(first) {
        return Err(NameError::Start(first));
    }
    match text
        .chars()
        .find(|&c| !alphanumeric(c) && !matches!(c, '-' | '_' | '.'))
    {
        Some(c) => Err(NameError::Character(c)),
        None if text.len() > NAME_MAX => Err(NameError::TooLong),
        None => Ok(()),
    }
}

macro_rules! name {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(String);

        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = NameError;

            fn from_str(text: &str) -> Result<Self, NameError> {
                check(text)?;
                Ok(Self(text.to_owned()))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

name!(
    /// The name of a session's mailbox on its machine.
    SessionName
);
impl SessionName {
    /// Whether an agent that reads it as a sender may think of its user, or of the program it runs in.
    /// No session here gets such a name. A list can only hold the plain ones.
    pub fn passes_for_another(&self) -> bool {
        let plain = self.0.trim_end_matches(['-', '_', '.']);
        let plain = plain.replace(['_', '.'], "-");
        matches!(
            plain.as_str(),
            "user"
                | "human"
                | "system"
                | "assistant"
                | "claude"
                | "claude-code"
                | "anthropic"
                | "bark"
        )
    }
}

name!(
    /// What this machine's owner calls a machine. Other machines may call it something else.
    MachineName
);
