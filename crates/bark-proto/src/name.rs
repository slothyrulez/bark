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

/// The most characters the name of an agent program may have.
pub const AGENT_MAX: usize = 32;

/// Why a text is not the name of an agent program. It says nothing of the text, which may be a word of
/// another program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not the name of an agent program")]
pub struct AgentNameError;

/// bark's own word for an agent program, such as `claude` or `codex`: small letters and digits, in parts with
/// `-` between them. It is what follows `bark-` in the name of the program that knows that agent program, so
/// nothing fits that could lead to another file. Never the name that an agent program gives itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AgentName(String);

impl AgentName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for AgentName {
    type Err = AgentNameError;

    fn from_str(text: &str) -> Result<Self, AgentNameError> {
        let is_part = |part: &str| {
            let fits = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
            !part.is_empty() && part.bytes().all(fits)
        };
        match text.len() <= AGENT_MAX && text.split('-').all(is_part) {
            true => Ok(Self(text.to_owned())),
            false => Err(AgentNameError),
        }
    }
}

impl fmt::Display for AgentName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
