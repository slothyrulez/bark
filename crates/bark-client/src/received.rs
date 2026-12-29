//! The files that other agents sent lie in one folder, which holds nothing else. Some agent programs ask their user before a
//! session reads there, and a session that mail woke stands at that question with nobody there. So `setup` puts one rule into
//! the settings of such a program: its sessions may read that folder. It is the only permission that bark writes anywhere, so
//! it is one text to the letter, and nothing else among the permissions is touched.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::folders::Folders;
use crate::shown;

type Object = Map<String, Value>;

/// What the rule does, for whoever is asked for a yes to it.
pub const DOES: &str = "It lets sessions read files that other agents sent them, without asking you. It allows no writing, and nothing \
    outside of that folder. Without it a session stops at a question when it gets a file, and reads no mail until you answer.\n";

/// What comes of it that there is no rule, or that another one goes before it.
const ASKS: &str = "A session may stop and ask you before it reads a file that another agent sent.";

/// So many lines of the user's settings are shown, and then only how many more there are.
const SHOWN: usize = 5;

/// What a setup says in place of the rule. That never stands in the way of the rest of bark. Not that there is none: one that
/// may be bark's can be there all the same.
pub fn no_rule(why: &str) -> String {
    format!("bark adds no rule for the files that other agents send: {why}. {ASKS}\n")
}

/// The same for permissions that are not in the form that is known.
fn odd(file: &str) -> String {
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
    /// One of bark's is there for a folder that gets none now, so it may open more than received files.
    HasToGo,
}

impl Reads {
    const ALL: [Self; 4] = [Self::Free, Self::NoRule, Self::Asks, Self::HasToGo];

    pub fn word(self) -> &'static str {
        match self {
            Self::Free => "free",
            Self::NoRule => "no rule",
            Self::Asks => "asks",
            Self::HasToGo => "has to go",
        }
    }

    pub fn of(said: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.word() == said)
    }

    /// `can_add` is only asked where the rule is missing.
    pub fn of_found(found: &Found, can_add: impl FnOnce() -> bool) -> Self {
        match found {
            Found {
                refused: Some(Refused::Always(_)),
                is_there: true,
                ..
            } => Self::HasToGo,
            Found {
                refused: Some(_), ..
            }
            | Found {
                before: Some(_), ..
            } => Self::Asks,
            Found { is_there: true, .. } => Self::Free,
            _ if can_add() => Self::NoRule,
            _ => Self::Asks,
        }
    }
}

/// The one rule of bark's. One that is there must be found and taken out also where bark gives none today, such as for a link.
/// Where bark never gave one, as for a path that no rule can name, there is no such text: a line like that is somebody else's.
pub struct ReadRule {
    form: &'static Form,
    /// As the variables of the environment name it, and where it really is. None if that is not known.
    folders: Vec<PathBuf>,
    text: Option<String>,
    /// Why there can be none, as a whole sentence.
    refused: Option<String>,
}

/// Why bark's rule does not go in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Whatever the settings hold. With the sentence about it.
    Always(String),
    /// These permissions are not in the form that is known.
    Odd,
}

/// What may go before bark's rule, with the key that it stands under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goes {
    /// A rule of somebody else that may be about the same folder.
    Before(&'static str),
    /// What is there is no list of rules, so nobody knows.
    Unknown(&'static str),
}

/// How the settings of an agent program stand to that rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub is_there: bool,
    pub refused: Option<Refused>,
    pub before: Option<Goes>,
    /// Rules that bark may have written for another data folder. They stay, and are named.
    pub others: Vec<String>,
}

impl Found {
    /// What is to say of it. `file` is the one with the settings.
    pub fn notes(&self, file: &Path) -> String {
        let named = shown::path(file);
        let note = match (&self.refused, self.before) {
            (Some(Refused::Always(why)), _) => why.clone(),
            (Some(Refused::Odd), _) => odd(&named),
            (None, Some(Goes::Before(key))) => format!(
                "A rule of yours under `{key}` in {named} goes before the one of bark, and may be about the same folder. {ASKS}\n"
            ),
            (None, Some(Goes::Unknown(key))) => format!(
                "What is under `{key}` in {named} is not a list of rules, so bark cannot tell what goes before its own. {ASKS}\n"
            ),
            (None, None) => String::new(),
        };
        note + &self.stays(file)
    }

    /// The same for `--remove`.
    pub fn stays(&self, file: &Path) -> String {
        let file = shown::path(file);
        let shown = self.others.iter().take(SHOWN).map(|rule| {
            let rule = shown::whole(rule);
            format!(
                "This rule in {file} may be an older one of bark's. It stays: take it out by hand if it is. {rule}\n"
            )
        });
        let shown: String = shown.collect();
        match self.others.len().saturating_sub(SHOWN) {
            0 => shown,
            more => shown + &format!("There are {more} more such rules in it.\n"),
        }
    }

    /// For a report, after `Rule for received files: `: only words from here.
    pub fn word(&self) -> &'static str {
        match (&self.refused, self.is_there, self.before) {
            (Some(Refused::Odd), ..) | (None, _, Some(Goes::Unknown(_))) => "not understood",
            (Some(Refused::Always(_)), false, _) => "none, for this path",
            (Some(Refused::Always(_)), true, _) => "there, for a path that gets none now",
            (None, false, _) => "missing",
            (None, true, None) => "there",
            (None, true, Some(Goes::Before(_))) => "there, but another rule goes before it",
        }
    }
}

impl ReadRule {
    /// For the folder of the bark that runs with this environment.
    pub fn of(form: &'static Form) -> Self {
        match Folders::data(|name| std::env::var_os(name)) {
            Ok(data) => Self::for_data(form, &data),
            Err(why) => Self {
                form,
                folders: Vec::new(),
                text: None,
                refused: Some(no_rule(&format!("its data folder is not known ({why})"))),
            },
        }
    }

    pub fn for_data(form: &'static Form, data: &Path) -> Self {
        let named = Folders::received_in(data);
        // The one that `inbox` names. An agent program may go by the real place alone.
        let (place, is_known) = place(data);
        let real = Folders::received_in(&place);
        let shows = shown::path(&real);
        let text = match real.to_str() {
            _ if !is_known => Err(format!(
                "{} leads through something that is not there yet, so nobody knows which folder that will be",
                shown::path(data)
            )),
            None => Err(format!("{shows} is not UTF-8")),
            Some(path) => match (form.cannot)(path) {
                Some(what) => Err(format!(
                    "{shows} has {what}, which no rule of {} can name",
                    form.agent
                )),
                None => Ok(text(form, path)),
            },
        };
        let (text, why) = match text {
            Ok(text) => (Some(text), is_plain(&real).err()),
            Err(why) => (None, Some(why)),
        };
        Self {
            form,
            text,
            refused: why.map(|why| no_rule(&why)),
            folders: vec![named, real],
        }
    }

    /// As it stands in the settings.
    pub fn text(&self) -> &str {
        self.text.as_deref().unwrap_or_default()
    }

    /// Whether bark gives no such rule now, so that one of its own that is there has to go.
    pub fn is_refused(&self) -> bool {
        self.refused.is_some()
    }

    /// What setup would do with the settings in this file, once it is known that something is to do.
    pub fn plan(&self, file: &Path) -> String {
        let file = shown::path(file);
        let entry = json!({"permissions": {"allow": [self.text]}});
        let entry = shown::json(&format!("{entry:#}"));
        match self.is_refused() {
            true => {
                format!("The rule that would go from {file}, where bark put it:\n\n{entry}\n")
            }
            false => format!("The rule, in {file}:\n\n{entry}\n\n{DOES}"),
        }
    }

    pub fn look(&self, settings: &Object) -> Found {
        let nothing = Object::new();
        let (permissions, is_odd) = match settings.get("permissions") {
            None => (&nothing, false),
            Some(Value::Object(permissions)) => (permissions, false),
            Some(_) => (&nothing, true),
        };
        let (allow, is_odd) = match permissions.get("allow") {
            None => (&[][..], is_odd),
            Some(Value::Array(allow)) => (&allow[..], is_odd),
            Some(_) => (&[][..], true),
        };
        let allow = || allow.iter().filter_map(Value::as_str);
        let refused = self.refused.clone().map(Refused::Always);
        Found {
            is_there: allow().any(|rule| self.is(rule)),
            refused: refused.or_else(|| is_odd.then_some(Refused::Odd)),
            before: self.before(permissions),
            others: allow()
                .filter(|rule| !self.is(rule) && may_be_barks(self.form, rule))
                .map(str::to_owned)
                .collect(),
        }
    }

    fn is(&self, rule: &str) -> bool {
        self.text.as_deref() == Some(rule)
    }

    /// What is known goes before what is not.
    fn before(&self, permissions: &Object) -> Option<Goes> {
        let is_about = |rule: &str| {
            let mut folders = self.folders.iter();
            folders.any(|folder| (self.form.about)(rule, folder))
        };
        let lists = || {
            let keys = ["deny", "ask"].into_iter();
            keys.filter_map(|key| Some((key, permissions.get(key)?)))
        };
        let before = lists().find(|(_, list)| {
            let rules = list.as_array().into_iter().flatten();
            rules.filter_map(Value::as_str).any(is_about)
        });
        let is_known = |list: &Value| {
            let rules = list.as_array();
            rules.is_some_and(|rules| rules.iter().all(Value::is_string))
        };
        let unknown = || lists().find(|(_, list)| !is_known(list));
        let before = before.map(|(key, _)| Goes::Before(key));
        before.or_else(|| unknown().map(|(key, _)| Goes::Unknown(key)))
    }

    /// Has the rule at the end of what is allowed, or not at all where bark gives none now. Says whether that changed anything.
    /// Permissions that are not in the form that is known stay as they are.
    pub fn put(&self, settings: &mut Object) -> bool {
        if self.is_refused() {
            return self.take(settings);
        }
        let found = self.look(settings);
        if found.is_there || found.refused.is_some() {
            return false;
        }
        let permissions = settings.entry("permissions").or_insert_with(|| json!({}));
        let Some(permissions) = permissions.as_object_mut() else {
            return false;
        };
        let allow = permissions.entry("allow").or_insert_with(|| json!([]));
        let Some(allow) = allow.as_array_mut() else {
            return false;
        };
        allow.push(self.text().into());
        true
    }

    /// Takes it out, with what is empty then, and says whether it was there. Nothing else in the permissions is in the way of
    /// that.
    pub fn take(&self, settings: &mut Object) -> bool {
        if !self.look(settings).is_there {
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
        allow.retain(|rule| rule.as_str() != self.text.as_deref());
        if allow.is_empty() {
            without(permissions, "allow");
        }
        if permissions.is_empty() {
            without(settings, "permissions");
        }
        true
    }
}

/// A rule only for a folder of bark's own, or for one that is not there yet. A link there may lead anywhere, now or later: to
/// the database, to the keys, to all that somebody has.
fn is_plain(folder: &Path) -> Result<(), String> {
    let what = match fs::symlink_metadata(folder) {
        Ok(it) if it.is_dir() => return Ok(()),
        Ok(it) if it.is_symlink() => "is a link, which may lead anywhere",
        Ok(_) => "is not a folder",
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => "cannot be looked at",
    };
    Err(format!("{} {what}", shown::path(folder)))
}

/// Whether this is to the letter how bark writes its rule, for the received files of any data folder.
fn may_be_barks(form: &Form, rule: &str) -> bool {
    let (start, end) = form.around;
    let Some(path) = rule.strip_prefix(start).and_then(|it| it.strip_suffix(end)) else {
        return false;
    };
    let mut plain = path.to_owned();
    for letter in form.escaped {
        plain = plain.replace(&format!("\\{letter}"), &letter.to_string());
    }
    let is_received = Path::new(&plain).ends_with("files");
    plain.starts_with('/') && is_received && text(form, &plain) == rule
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
    lies_in(folder, begins, ignores_case) || lies_in(begins, folder, ignores_case)
}

/// Whether the first is the second or lies in it, by the paths as they are or by where they really are.
pub fn lies_in(inner: &Path, outer: &Path, ignores_case: bool) -> bool {
    let compared = |path: &Path| match ignores_case {
        true => PathBuf::from(path.to_string_lossy().to_lowercase()),
        false => path.to_path_buf(),
    };
    let both = |path: &Path| [compared(path), compared(&real(path))];
    let outer = both(outer);
    let mut inner = both(inner).into_iter();
    inner.any(|inner| outer.iter().any(|outer| inner.starts_with(outer)))
}

fn real(folder: &Path) -> PathBuf {
    place(folder).0
}

/// Where a folder really is, or will be: what is there of its path without links, and then the rest. The same before the folder
/// is there and after, however its path was written. And whether that is known: a `..` or a link behind what is not there yet leads
/// where nobody can say.
fn place(folder: &Path) -> (PathBuf, bool) {
    for there in folder.ancestors() {
        if let (Ok(mut real), Ok(rest)) = (there.canonicalize(), folder.strip_prefix(there)) {
            let goes_up = rest.components().any(|part| part == Component::ParentDir);
            let first = rest.components().next();
            let is_link = first.is_some_and(|first| real.join(first).is_symlink());
            for part in rest.components() {
                match part {
                    Component::Normal(name) => real.push(name),
                    Component::ParentDir => {
                        real.pop();
                    }
                    _ => {}
                }
            }
            return (real, !goes_up && !is_link);
        }
    }
    (folder.to_path_buf(), true)
}
