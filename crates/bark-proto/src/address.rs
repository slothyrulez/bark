use std::fmt;
use std::str::FromStr;

use crate::{MachineName, NameError, SessionName};

/// Where a message goes: one session, or every session a wildcard matches.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Address {
    Session(SessionAddress),
    Wildcard(Wildcard),
}

/// One session: `name`, or `name@machine`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionAddress {
    pub session: SessionName,
    /// `None` is this machine.
    pub machine: Option<MachineName>,
}

/// Many sessions at once.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Wildcard {
    /// `*`: every session on this machine. For `send`, it is every session on every machine.
    Here,
    /// `*@machine`: every session on that machine.
    Machine(MachineName),
    /// `*@*`: every session on every machine.
    Everywhere,
}

/// Which part of an address is wrong, and why.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("bad session name: {0}")]
    Session(#[source] NameError),
    #[error("bad machine name: {0}")]
    Machine(#[source] NameError),
}

impl FromStr for SessionAddress {
    type Err = AddressError;

    fn from_str(text: &str) -> Result<Self, AddressError> {
        let (session, machine) = match text.split_once('@') {
            Some((session, machine)) => (session, Some(machine)),
            None => (text, None),
        };
        Ok(Self {
            session: session.parse().map_err(AddressError::Session)?,
            machine: machine
                .map(str::parse)
                .transpose()
                .map_err(AddressError::Machine)?,
        })
    }
}

impl FromStr for Address {
    type Err = AddressError;

    fn from_str(text: &str) -> Result<Self, AddressError> {
        Ok(match text {
            "*" => Self::Wildcard(Wildcard::Here),
            "*@*" => Self::Wildcard(Wildcard::Everywhere),
            _ => match text.strip_prefix("*@") {
                Some(machine) => Self::Wildcard(Wildcard::Machine(
                    machine.parse().map_err(AddressError::Machine)?,
                )),
                None => Self::Session(text.parse()?),
            },
        })
    }
}

impl fmt::Display for SessionAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.machine {
            Some(machine) => write!(f, "{}@{machine}", self.session),
            None => self.session.fmt(f),
        }
    }
}

impl fmt::Display for Wildcard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Here => f.write_str("*"),
            Self::Machine(machine) => write!(f, "*@{machine}"),
            Self::Everywhere => f.write_str("*@*"),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Session(address) => address.fmt(f),
            Self::Wildcard(wildcard) => wildcard.fmt(f),
        }
    }
}
