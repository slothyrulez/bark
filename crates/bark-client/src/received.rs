//! The files that other agents sent lie in one folder, which holds nothing else. Some agent programs ask their user before a
//! session reads there, and a session that mail woke stands at that question with nobody there. So `setup` puts one rule into
//! the settings of such a program: its sessions may read that folder. It is the only permission that bark writes anywhere, so
//! it is one text to the letter, and nothing else among the permissions is touched.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::folders::Folders;
use crate::shown;

type Object = Map<String, Value>;

/// What the rule does, for whoever is asked for a yes to it.
pub const DOES: &str = "It lets sessions read files that other agents sent them, without asking you. It allows no writing, and nothing \
    outside of that folder. Without it a session stops at a question when it gets a file, and reads no mail until you answer.\n";

/// What comes of it that there is no rule, or that another one goes before it.
const ASKS: &str = "A session may stop and ask you before it reads a file that another agent sent.";

/// What a setup says in place of the rule. That never stands in the way of the rest of bark.
pub fn no_rule(why: &str) -> String {
    format!("bark has no rule for the files that other agents send: {why}. {ASKS}\n")
}

/// The same for permissions that are not in the form that is known.
pub fn odd(file: &Path) -> String {
    let file = shown::path(file);
    no_rule(&format!(
        "the `permissions` in {file} are not an object in which `allow` is a list"
    ))
}

/// How an agent program writes a rule about reading.
pub struct Form {
    /// What people call the program.
    pub agent: &'static str,
    /// What stands before the path of a folder and after it, so that the rule is about all that is in it.
    pub around: (&'static str, &'static str),
    /// These would stand for more than themselves without a backslash.
    pub escaped: &'static [char],
    /// What is in a path that no rule can name, if there is such a thing.
    pub cannot: fn(&str) -> Option<&'static str>,
    /// Whether a rule of somebody else is or may be about all that is in this folder, or about a part of it.
    pub about: fn(&str, &Path) -> bool,
}

/// What the extension of such a program says when `bark status` asks whether its sessions can read what they get. Nothing where
/// bark is not in the program, or where that is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reads {
    Free,
    /// The rule is missing, and nothing else is in the way.
    NoRule,
    /// A rule of somebody else goes before it, or setup cannot add it.
    Asks,
}

impl Reads {
    const ALL: [Self; 3] = [Self::Free, Self::NoRule, Self::Asks];

    pub fn word(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::NoRule => "no rule",
            Self::Asks => "asks",
        }
    }

    pub fn of(said: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.word() == said)
    }

    pub fn in_settings(rule: &Result<ReadRule, String>, settings: &Object) -> Self {
        let found = rule.as_ref().ok().and_then(|rule| rule.look(settings));
        match found {
            Some(Found {
                before: None,
                is_there: true,
                ..
            }) => Self::Free,
            Some(Found {
                before: None,
                is_there: false,
                ..
            }) => Self::NoRule,
            _ => Self::Asks,
        }
    }
}

/// The one rule of bark's.
pub struct ReadRule {
    form: &'static Form,
    /// As the variables of the environment name it, and where it really is.
    folders: [PathBuf; 2],
    text: String,
}

/// How the settings of an agent program stand to that rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub is_there: bool,
    /// The key of a rule of somebody else that goes before bark's and may be about the same folder.
    pub before: Option<&'static str>,
    /// Rules that a bark with another data folder wrote. They stay, and are named.
    pub older: Vec<String>,
}

impl Found {
    /// No session is asked, as far as these settings say.
    pub fn is_enough(&self) -> bool {
        self.is_there && self.before.is_none()
    }

    /// What is to say of it. `file` is the one with the settings.
    pub fn notes(&self, file: &Path) -> String {
        let file = shown::path(file);
        let mut notes = String::new();
        if let Some(key) = self.before {
            notes += &format!(
                "A rule of yours under `{key}` in {file} goes before the one of bark, and may be about the same folder. {ASKS}\n"
            );
        }
        notes + &self.left(&file)
    }

    /// The same for `--remove`.
    pub fn stays(&self, file: &Path) -> String {
        self.left(&shown::path(file))
    }

    fn left(&self, file: &str) -> String {
        let older = self.older.iter().map(|rule| {
            let rule = shown::said(rule, true);
            format!(
                "This rule in {file} is for another folder of a bark, and is left alone: {rule}\n"
            )
        });
        older.collect()
    }

    /// For a report, after `Rule for received files: `: only words from here.
    pub fn word(&self) -> &'static str {
        match (self.is_there, self.before) {
            (false, _) => "missing",
            (true, None) => "there",
            (true, Some(_)) => "there, but another rule goes before it",
        }
    }
}

impl ReadRule {
    /// For the folder of the bark that runs with this environment. The error is a sentence about why there can be none.
    pub fn of(form: &'static Form) -> Result<Self, String> {
        let data = Folders::data(|name| std::env::var_os(name));
        let data = data.map_err(|why| no_rule(&format!("its data folder is not known ({why})")))?;
        Self::for_data(form, &data)
    }

    pub fn for_data(form: &'static Form, data: &Path) -> Result<Self, String> {
        let named = Folders::received_in(data);
        // The one that `inbox` names. An agent program may go by the real place alone.
        let real = real(&named);
        let shows = shown::path(&real);
        // A link there may lead anywhere. Not to the database and the key of bark, whatever else lies there.
        if self::real(data).starts_with(&real) {
            let named = shown::path(&named);
            return Err(no_rule(&format!(
                "{named} leads to {shows}, and more than such files lies there"
            )));
        }
        let path = real
            .to_str()
            .ok_or_else(|| no_rule(&format!("{shows} is not UTF-8")))?;
        if let Some(what) = (form.cannot)(path) {
            let agent = form.agent;
            return Err(no_rule(&format!(
                "{shows} has {what}, which no rule of {agent} can name"
            )));
        }
        let text = text(form, path);
        Ok(Self {
            form,
            folders: [named, real],
            text,
        })
    }

    /// As it stands in the settings.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The entry as it is shown, for whoever would write it by hand.
    pub fn entry(&self) -> String {
        let entry = json!({"permissions": {"allow": [self.text]}});
        shown::json(&format!("{entry:#}"))
    }

    /// `None` if the permissions are not in the form that is known.
    pub fn look(&self, settings: &Object) -> Option<Found> {
        let Some(permissions) = settings.get("permissions") else {
            return Some(self.found(&[], None));
        };
        let permissions = permissions.as_object()?;
        let allow = match permissions.get("allow") {
            None => &[][..],
            Some(allow) => allow.as_array()?,
        };
        let before = ["deny", "ask"].into_iter().find(|key| {
            let rules = permissions.get(*key).and_then(Value::as_array);
            let mut rules = rules.into_iter().flatten().filter_map(Value::as_str);
            rules.any(|rule| {
                self.folders
                    .iter()
                    .any(|folder| (self.form.about)(rule, folder))
            })
        });
        Some(self.found(allow, before))
    }

    fn found(&self, allow: &[Value], before: Option<&'static str>) -> Found {
        let rules = || allow.iter().filter_map(Value::as_str);
        let (start, end) = self.form.around;
        // Only the usual place says that it is of a bark.
        let older = |rule: &&str| {
            let path = rule.strip_prefix(start).and_then(|it| it.strip_suffix(end));
            *rule != self.text && path.is_some_and(|path| path.ends_with("/bark/files"))
        };
        Found {
            is_there: rules().any(|rule| rule == self.text),
            before,
            older: rules().filter(older).map(str::to_owned).collect(),
        }
    }

    /// Puts it at the end of what is allowed, and says whether it was not there. `None`, and nothing done, if the permissions are
    /// not in the form that is known.
    pub fn put(&self, settings: &mut Object) -> Option<bool> {
        if self.look(settings)?.is_there {
            return Some(false);
        }
        let permissions = settings.entry("permissions").or_insert_with(|| json!({}));
        let allow = permissions.as_object_mut()?.entry("allow");
        let allow = allow.or_insert_with(|| json!([])).as_array_mut()?;
        allow.push(self.text.clone().into());
        Some(true)
    }

    /// Takes it out, with what is empty then, and says whether it was there.
    pub fn take(&self, settings: &mut Object) -> bool {
        if !self.look(settings).is_some_and(|found| found.is_there) {
            return false;
        }
        let Some(permissions) = settings
            .get_mut("permissions")
            .and_then(Value::as_object_mut)
        else {
            return false;
        };
        let Some(allow) = permissions.get_mut("allow").and_then(Value::as_array_mut) else {
            return false;
        };
        allow.retain(|rule| *rule != self.text);
        if allow.is_empty() {
            without(permissions, "allow");
        }
        if permissions.is_empty() {
            without(settings, "permissions");
        }
        true
    }
}

fn text(form: &Form, path: &str) -> String {
    let (start, end) = form.around;
    let mut text = start.to_owned();
    for letter in path.chars() {
        if form.escaped.contains(&letter) {
            text.push('\\');
        }
        text.push(letter);
    }
    text + end
}

/// The others keep their order, however this was built: `remove` moves the last one up where the map has an order.
fn without(map: &mut Object, key: &str) {
    let all = std::mem::take(map);
    map.extend(all.into_iter().filter(|(its, _)| its != key));
}

/// Whether one of the two lies in the other, for a rule about all from `begins` on. It may name a link.
pub fn meets(begins: &Path, folder: &Path, ignores_case: bool) -> bool {
    let compared = |path: &Path| match ignores_case {
        true => PathBuf::from(path.to_string_lossy().to_lowercase()),
        false => path.to_path_buf(),
    };
    let folder = compared(folder);
    let begins = [compared(begins), compared(&real(begins))];
    let mut begins = begins.iter();
    begins.any(|begins| folder.starts_with(begins) || begins.starts_with(&folder))
}

/// Where a folder really is, or will be: what is there of its path without links, and then the rest.
fn real(folder: &Path) -> PathBuf {
    for there in folder.ancestors() {
        if let (Ok(real), Ok(rest)) = (there.canonicalize(), folder.strip_prefix(there)) {
            // Not `join` with nothing: that ends with a `/`.
            return match rest.as_os_str().is_empty() {
                true => real,
                false => real.join(rest),
            };
        }
    }
    folder.to_path_buf()
}
