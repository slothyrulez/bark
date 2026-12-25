//! Takes what is private out of a text. It does not look for that, because nobody can list it all:
//! only what is known to be harmless stays.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::LazyLock;

use bark_node::{MachineKey, MessageId, SessionName};

/// For whatever is not known.
pub const HIDDEN: &str = "***";

const CRATES: [&str; 6] = [
    "bark",
    "bark-client",
    "bark-link",
    "bark-node",
    "bark-proto",
    "bark-store",
];

/// Those of bark's own texts, of the names of its files, and of the errors of the
/// system.
static KNOWN: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("known_words.txt").split_whitespace().collect());

/// What each name is called instead. The same one gets the same number every time.
#[derive(Default)]
pub struct Names {
    machines: Vec<MachineKey>,
    sessions: Vec<(SessionName, MachineKey)>,
    messages: Vec<String>,
    addresses: Vec<IpAddr>,
    keys: Vec<String>,
}

impl Names {
    /// The first one is this machine.
    pub fn machine(&mut self, machine: MachineKey) -> String {
        format!("machine-{}", number(&mut self.machines, machine))
    }

    /// Two machines may have a session with the same name.
    pub fn session(&mut self, session: &SessionName, machine: MachineKey) -> String {
        let number = number(&mut self.sessions, (session.clone(), machine));
        match self.machine(machine).as_str() {
            "machine-1" => format!("session-{number}"),
            machine => format!("session-{number}@{machine}"),
        }
    }

    pub fn message(&mut self, message: MessageId) -> String {
        format!(
            "message-{}",
            number(&mut self.messages, message.to_string())
        )
    }

    pub fn text(&mut self, text: &str) -> String {
        let words = text.split_whitespace().map(|word| self.word(word));
        words.collect::<Vec<_>>().join(" ")
    }

    fn word(&mut self, word: &str) -> String {
        let rest = word.trim_start_matches(['(', '[', '{', '<', '"', '\'', '`']);
        let start = &word[..word.len() - rest.len()];
        let core = rest.trim_end_matches([
            ')', ']', '}', '>', '"', '\'', '`', ',', '.', ';', ':', '!', '?',
        ]);
        let end = &rest[core.len()..];
        if core.is_empty() {
            return word.into();
        }
        // `[::1]:7710` loses its first bracket above.
        let bracketed = format!("[{core}");
        let address = core.parse().or_else(|_| {
            let at = core.parse().or_else(|_| bracketed.parse());
            at.map(|at: SocketAddr| at.ip())
        });
        let new = if let Ok(address) = address {
            format!("address-{}", number(&mut self.addresses, address))
        } else if let Ok(message) = core.parse() {
            self.message(message)
        } else if let Some(machine) = self.machines.iter().find(|its| its.to_string() == core) {
            self.machine(*machine)
        } else if core.len() == 64 && core.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            format!("key-{}", number(&mut self.keys, core.into()))
        } else if is_harmless(core) {
            core.into()
        } else {
            HIDDEN.into()
        };
        format!("{start}{new}{end}")
    }
}

/// The name of the file of an extension, such as `bark-claude`. Somebody chose that name, and it may be that of
/// a person or of a customer: it is shown if bark knows each word of it.
pub fn extension(agent: &str) -> String {
    let harmless = |part| is_short_number(part) || KNOWN.contains(part);
    let agent = Some(agent).filter(|agent| agent.split('-').all(harmless));
    format!("bark-{}", agent.unwrap_or(HIDDEN))
}

/// From 1.
fn number<T: PartialEq>(known: &mut Vec<T>, one: T) -> usize {
    let at = known.iter().position(|its| *its == one);
    let at = at.unwrap_or_else(|| {
        known.push(one);
        known.len() - 1
    });
    at + 1
}

fn is_harmless(word: &str) -> bool {
    is_short_number(word) || is_place(word) || is_known(word)
}

fn is_short_number(word: &str) -> bool {
    (1..=5).contains(&word.len()) && word.bytes().all(|byte| byte.is_ascii_digit())
}

pub fn is_known(word: &str) -> bool {
    let word = word.strip_suffix("'s").unwrap_or(word).to_lowercase();
    let parts = word.split(['-', '_', ':', '(', ')']);
    word.is_ascii()
        && parts
            .filter(|part| !part.is_empty())
            .all(|part| KNOWN.contains(part))
}

/// `crates/bark-node/src/node.rs:12:5`, where bark crashed.
fn is_place(word: &str) -> bool {
    let Some((file, at)) = word.split_once(".rs:") else {
        return false;
    };
    let file = file
        .strip_prefix("crates/")
        .and_then(|file| file.split_once("/src/"));
    file.is_some_and(|(name, file)| CRATES.contains(&name) && file.split('/').all(is_known))
        && at.split(':').all(is_short_number)
}

/// Of a program or a system: numbers with dots, a commit in brackets, and known words.
pub fn version(text: &str) -> String {
    let part = |part: &str| {
        let is_number = part
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'.');
        if is_number || is_known(part) {
            part.to_owned()
        } else {
            HIDDEN.into()
        }
    };
    let word = |word: &str| {
        let commit = word.strip_prefix('(').and_then(|it| it.strip_suffix(')'));
        match commit {
            Some(commit) if commit.bytes().all(|byte| byte.is_ascii_hexdigit()) => word.to_owned(),
            Some(commit) => format!("({})", part(commit)),
            None => word.split('-').map(part).collect::<Vec<_>>().join("-"),
        }
    };
    text.split_whitespace()
        .map(word)
        .collect::<Vec<_>>()
        .join(" ")
}
