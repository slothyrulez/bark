//! Puts bark into Hermes, and takes it out again: a plugin of two files, which are bark's alone, and three things in the
//! settings of Hermes. Those are its user's, so only Hermes's own commands change them. And no server `bark` there: the
//! model would see two barks, and might read the mailbox of the wrong one.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use bark_client::setup::{
    AGAIN, Blocker, Lies, NOTHING, Texts, Unread, beside, can_write_beside, checked,
    named_or_beside, put, shared_with_mail,
};
use bark_client::switch::{Agent, Removed, Switch, Waking};
use bark_client::{NOT_INSTALLED, NOTHING_TO_DO, Unanswered, ask, same_program, shown, state_fits};

use crate::hermes::{self, Failed, Hermes, LINES, Server, Settings, folder, found};

/// The plugin: its code, which names the bark that it starts, and what Hermes reads about it.
const CODE: Texts = Texts(&[include_str!("plugin/__init__.py")]);
const ABOUT: Texts = Texts(&[include_str!("plugin/plugin.yaml")]);
/// Longer than any of these with any path is: then it is not bark's.
const LONGEST_FILE: u64 = 256 * 1024;

/// How long `hermes` may take to say its version, and how much is kept of what it says. A change of this that takes
/// `state` over its time does not build.
const AGENT: Duration = Duration::from_secs(6);
const _: () = assert!(state_fits(&[AGENT]));
const MOST: usize = 16 * 1024;

/// What `agent: ` says when there is no Hermes. Then nothing more is said.
const NOT_FOUND: &str = "not found";
/// Not "is not installed": somebody may reach theirs in another way.
const NO_HERMES: &str = "bark finds no Hermes: `hermes` is not on the PATH.";
const ONCE_STARTED: &str = "A Hermes that runs has it once it is started again.\n";
/// The plugin asks again whether it may wake after a turn.
const AFTER_ITS_TURN: &str = "A session that is open now is woken once its next turn has ended.\n";

/// For the switch, and what it says.
const HERMES: Agent = Agent {
    name: "Hermes",
    word: "hermes",
    session: "session of Hermes",
};

#[derive(Clone, Copy, PartialEq)]
pub enum Change {
    Show,
    /// And turn waking on, whatever was said before.
    Write {
        wake: bool,
    },
    Remove,
}

/// What it says when it is done and how it ends then, or why it is not done.
pub fn setup(change: Change, bark: Option<&Path>) -> Result<(String, u8), String> {
    let files = Files::locate();
    let named = files.and_then(|files| Ok((files, bark.map(checked).transpose()?)));
    if change == Change::Remove {
        // What is taken out is known without a bark, and without the place of this program.
        return remove(&named?.0);
    }
    let Some(program) = found() else {
        // Only Hermes changes its settings, so without it there is nothing to say or to do, whatever else is wrong. A fault
        // only for whoever wants to change something in it.
        return match change {
            Change::Show => Ok((format!("{NO_HERMES}\n"), NOT_INSTALLED)),
            _ => Err(format!(
                "`hermes` is not on the PATH{NOTHING}. Is Hermes installed?"
            )),
        };
    };
    let (files, named) = named?;
    let bark = match named {
        Some(bark) => bark,
        None => beside()?,
    };
    let plan = Plan::of(files, program, bark)?;
    match change {
        Change::Write { wake } => plan.carry_out(wake).map(|said| (said, 0)),
        _ => plan.shown(),
    }
}

/// The files of the plugin whole, as `--write` writes them for this bark.
pub fn files(bark: Option<&Path>) -> Result<(String, u8), String> {
    let files = Files::locate()?;
    let bark = named_or_beside(bark)?;
    let whole = |part| format!("{}:\n\n{}", shown::path(&files.of(part)), text(part, &bark));
    Ok((PARTS.map(whole).join("\n"), 0))
}

/// Whether bark may wake a session of the Hermes that its user has now.
pub fn switch() -> Result<Switch, String> {
    Ok(Switch::of(HERMES, &folder()?))
}

/// The same for the one that started this. `setup` may have been run for another profile since.
pub fn switch_of_the_session() -> Result<Switch, String> {
    Ok(Switch::of(HERMES, &hermes::folder_of_the_session()?))
}

/// For a bug report: the version of Hermes after `agent: `, then how each of bark's two files stands there. Only sentences from
/// here and the number of the version. It asks Hermes for nothing else: any other command may first finish an update of
/// Hermes, and only such a one says what the settings hold.
pub fn state(bark: Option<&Path>) -> String {
    let agent = agent();
    // Every machine gets every extension, so this is the usual case. What a Hermes left behind says nothing.
    if agent == NOT_FOUND {
        return format!("agent: {agent}\n");
    }
    let Ok(files) = Files::locate() else {
        return format!("agent: {agent}\nSettings: not found\n");
    };
    // Whether the bark that asks is a program at its place is not for a report to judge.
    let bark = match bark {
        Some(bark) => bark.to_str().map(str::to_owned),
        None => beside().ok(),
    };
    // `setup` goes by the text of a path. But a report says how things are, and a link to this bark starts it.
    let starts = |named: &str| match bark.as_deref() {
        Some(asks) if named == asks => "starts this bark",
        Some(asks) if same_program(named, asks) => "starts this bark, by another path",
        _ => "starts another bark than this one",
    };
    let part = |part: Part| match files.lies(part) {
        Err(_) => "cannot be read".into(),
        Ok(Lies::Nothing) => "missing".into(),
        Ok(Lies::Foreign) => "another file has the name".into(),
        Ok(Lies::Own { its, .. }) => {
            let stands = its.bark.as_deref().map_or("is there", starts);
            let older = if its.is_now {
                ""
            } else {
                ", with an older text"
            };
            format!("{stands}{older}")
        }
    };
    format!(
        "agent: {agent}\nFile of the plugin: {}\nFile about the plugin: {}\nSettings: not looked at\nWaking: {}\n",
        part(Part::Code),
        part(Part::About),
        files.switch.stands().word()
    )
}

/// The version of Hermes, or why there is none.
fn agent() -> String {
    let Some(hermes) = found() else {
        return NOT_FOUND.into();
    };
    let mut hermes = Command::new(hermes);
    // From a folder that is no project.
    hermes.current_dir("/").arg("--version");
    match ask(&mut hermes, AGENT, MOST) {
        Ok(answer) => {
            let said: Vec<_> = answer.lines().collect();
            hermes::version(&said.join("\n"))
                .unwrap_or("says nothing")
                .into()
        }
        Err(Unanswered::Missing | Unanswered::Unstarted) => "does not start".into(),
        Err(Unanswered::Silent) => "does not answer".into(),
    }
}

/// One of the two files of the plugin.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    About,
    Code,
}

impl Part {
    fn name(self) -> &'static str {
        match self {
            Self::Code => "__init__.py",
            Self::About => "plugin.yaml",
        }
    }
}

/// In the order in which they are written.
const PARTS: [Part; 2] = [Part::Code, Part::About];

/// How a file of the plugin stands.
struct Its {
    /// The bark that it starts, if it is the one that starts one.
    bark: Option<String>,
    /// It has the text of now.
    is_now: bool,
}

/// What of Hermes's folder bark reads and writes itself.
struct Files {
    folder: PathBuf,
    /// bark's own, whether it wakes.
    switch: Switch,
}

impl Files {
    fn locate() -> Result<Self, String> {
        let folder = folder()?;
        let switch = Switch::of(HERMES, &folder);
        Ok(Self { folder, switch })
    }

    /// The folder of the plugin, which is bark's.
    fn plugin(&self) -> PathBuf {
        self.folder.join("plugins/bark")
    }

    fn of(&self, part: Part) -> PathBuf {
        self.plugin().join(part.name())
    }

    /// The file with the settings, for a sentence.
    fn settings(&self) -> String {
        shown::path(&hermes::settings(&self.folder))
    }

    /// What lies in the place of a file of the plugin.
    fn lies(&self, part: Part) -> Result<Lies<Its>, Unread> {
        Lies::at(&self.of(part), LONGEST_FILE, |text| match part {
            Part::Code => CODE.parse(text).map(|its| Its {
                bark: Some(its.bark),
                is_now: its.is_now,
            }),
            Part::About => {
                let is_now = ABOUT.is_now(text)?;
                let bark = None;
                Some(Its { bark, is_now })
            }
        })
    }

    /// What else is in that folder, but for what Python keeps of bark's own file. Hermes takes a plugin out with all of its folder.
    fn has_more(&self) -> bool {
        let Ok(all) = fs::read_dir(self.plugin()) else {
            return false;
        };
        let own = |name: &str| PARTS.iter().any(|part| part.name() == name);
        all.flatten().any(|it| {
            let name = it.file_name();
            let is_plain = it.file_type().is_ok_and(|kind| kind.is_dir());
            match name.to_str() {
                Some("__pycache__") if is_plain => !is_of_python(&it.path()),
                Some(name) => !own(name),
                None => true,
            }
        })
    }
}

/// Whether a folder has only what Python keeps of `__init__.py`.
fn is_of_python(folder: &Path) -> bool {
    let is_kept = |name: &str| name.starts_with("__init__.") && name.ends_with(".pyc");
    fs::read_dir(folder).is_ok_and(|mut all| {
        all.all(|it| it.is_ok_and(|it| it.file_name().to_str().is_some_and(is_kept)))
    })
}

/// What bark writes there.
fn text(part: Part, bark: &str) -> String {
    match part {
        Part::Code => CODE.render(bark),
        Part::About => ABOUT.render(bark),
    }
}

/// About a server `bark` that starts no bark.
fn not_barks(file: &str) -> Blocker {
    Blocker {
        what: format!("the server `bark` in {file} is not bark's"),
        then: format!("give it another name there or take it out by hand{AGAIN}"),
    }
}

/// About something else in the place of a file of bark's.
fn not_written(file: &Path) -> Blocker {
    Blocker {
        what: format!("{} is not as bark writes it", shown::path(file)),
        then: format!("move it out of that folder{AGAIN}"),
    }
}

/// Takes out what is bark's, each part on its own: nothing is worse half done. The switch goes first: nobody shall have to
/// mend something else before bark stops waking. What somebody else has under one of the names stays, and is said.
fn remove(files: &Files) -> Result<(String, u8), String> {
    // What of bark is out, and what is not or may not be, and why.
    let mut out = Vec::new();
    let mut left = Vec::new();
    // What is to say when all went well.
    let mut said = String::new();
    let mut has_changed = false;
    // What Hermes said of what failed, which comes last.
    let mut words = String::new();
    let stays = |why: Failed, left: &mut Vec<String>, words: &mut String| {
        left.push(why.what);
        *words += &why.said;
    };

    // What is to say of a no to waking, only where there is something else to say.
    let mut no = String::new();
    match files.switch.remove() {
        Ok(Removed::Nothing) => {}
        Ok(Removed::Said(text)) => {
            said = text;
            has_changed = true;
        }
        Ok(Removed::No(text)) => no = text,
        Err(error) => left.push(error.to_string()),
    }

    let hermes = found().map(|program| Hermes {
        program,
        folder: files.folder.clone(),
    });
    // Hermes, once it has said what its settings hold.
    let asked = hermes.as_ref().and_then(|hermes| match hermes.settings() {
        Ok(settings) => Some((hermes, settings)),
        Err(why) => {
            let what = format!(
                "{}, so bark cannot tell whether {} has a server `bark`",
                why.what,
                files.settings()
            );
            stays(Failed { what, ..why }, &mut left, &mut words);
            None
        }
    });

    // The files, of which bark knows its own. What else is under the name of the plugin is somebody's.
    let mut own = Vec::new();
    let mut is_foreign = false;
    for part in PARTS {
        let path = files.of(part);
        match files.lies(part) {
            Err(why) => {
                is_foreign = true;
                left.push(format!("{why}, so bark cannot tell whether it is bark's"));
            }
            Ok(Lies::Nothing) => {}
            Ok(Lies::Foreign) => {
                is_foreign = true;
                said += &not_written(&path).stays();
            }
            Ok(Lies::Own { is_link, .. }) => own.push((path, is_link)),
        }
    }
    let is_shared = files.has_more();
    let is_link = files.plugin().is_symlink() || own.iter().any(|(_, is_link)| *is_link);
    let mut is_still_named = asked.as_ref().is_some_and(|(_, it)| it.is_enabled);
    let has_name = |settings: &Settings| {
        settings.is_enabled || settings.is_disabled || settings.takes_lines.is_some()
    };
    if let Some((hermes, settings)) = &asked
        && has_name(settings)
        && !is_foreign
    {
        // Its command takes the whole folder with it. Without the files it does not know the plugin.
        let keeps_name = own.is_empty() || is_link || is_shared;
        let taken = match keeps_name {
            true if settings.takes_lines.is_some() => hermes
                .does(&["config", "unset", "plugins.entries.bark"])
                .map(drop),
            true => Ok(()),
            // It may end well and do nothing.
            false => hermes
                .does(&["plugins", "remove", "bark"])
                .and_then(|_| hermes.settings())
                .map(|now| is_still_named = now.is_enabled),
        };
        if let Err(why) = taken {
            stays(why, &mut left, &mut words);
        }
    }
    // Whether nothing of it stays.
    let mut is_out = !own.is_empty();
    for (path, is_link) in own {
        let file = shown::path(&path);
        // The link, where it is one, and not what it leads to.
        match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                is_out = false;
                left.push(format!("cannot take out {file}: {error}"));
            }
            _ if is_link => {
                said += &format!("{file} was a link. The file that it led to is still there.\n");
            }
            _ => {}
        }
    }
    if is_out {
        out.push("The plugin is out");
        // They stay where something else is in them.
        let kept = files.plugin().join("__pycache__");
        if !kept.is_symlink() && is_of_python(&kept) {
            let _ = fs::remove_dir_all(kept);
        }
        let _ = fs::remove_dir(files.plugin());
    }

    let is_barks = |settings: &Settings| matches!(settings.server, Some(Server::Barks(_)));
    let server = asked
        .as_ref()
        .and_then(|(hermes, it)| Some((hermes, it.server.as_ref()?)));
    match server {
        None => {}
        Some((_, Server::Foreign)) => said += &not_barks(&files.settings()).stays(),
        Some((hermes, Server::Barks(entry))) => {
            let file = files.settings();
            let takes_out = || -> Result<(), Failed> {
                hermes.does(&["mcp", "remove", "bark"])?;
                // It also ends well when it did nothing.
                match is_barks(&hermes.settings()?) {
                    true => Err(format!(
                        "the server `bark` is still in {file}, though `hermes mcp remove bark` did not fail"
                    )
                    .into()),
                    false => Ok(()),
                }
            };
            match takes_out() {
                Err(why) => stays(why, &mut left, &mut words),
                Ok(()) => {
                    out.push("The server is out");
                    // Somebody set that, and it is gone with the entry.
                    let had = entry.more();
                    let had = had.map(|more| format!(" It had {more}, which bark does not write."));
                    said += &format!(
                        "The server `bark` is gone from {file}.{}\n",
                        had.unwrap_or_default()
                    );
                }
            }
        }
    }

    if !left.is_empty() {
        let out = match out.as_slice() {
            [] if has_changed => String::new(),
            [] => ". Nothing changed".into(),
            out => format!(". {}", out.join(". ")),
        };
        let said = match said.trim_end() {
            "" => String::new(),
            said => format!(". {}", said.replace('\n', " ")),
        };
        return Err(format!("{}{out}{said}{words}", left.join(". ")));
    }
    if is_still_named {
        // What is left may be a plugin of theirs.
        let passes = match is_foreign {
            true => "",
            false => " Hermes passes over a name without a plugin.",
        };
        said += &format!(
            "`plugins.enabled` in {} still names `bark`.{passes}\n",
            files.settings()
        );
    }
    if hermes.is_none() && names_bark(&files.folder) {
        said += &format!(
            "{} still names bark, and only Hermes changes that file. Take it out by hand if it shall go.\n",
            files.settings()
        );
    }
    if !out.is_empty() {
        let gone =
            "bark is no longer in Hermes. One that runs may keep it until it is started again.";
        return Ok((format!("{gone}\n{said}{no}"), 0));
    }
    if hermes.is_some() {
        return Ok((format!("bark is not in Hermes.\n{said}{no}"), 0));
    }
    // bark does not show what is said with a 4.
    let code = if said.is_empty() { NOT_INSTALLED } else { 0 };
    Ok((
        format!("{NO_HERMES} Nothing of bark is in its folder.\n{said}"),
        code,
    ))
}

/// Whether the word stands anywhere in the settings. For a Hermes that is not there any more, so nobody can ask it.
fn names_bark(folder: &Path) -> bool {
    let text = bark_client::read_file(&hermes::settings(folder), 64 * 1024 * 1024);
    let text = text.ok().flatten().unwrap_or_default();
    text.windows(4).any(|it| it == b"bark")
}

enum FileStep {
    Keep,
    Add,
    /// With what is there now, and what was there.
    Replace(&'static str, &'static str),
    Blocked(Blocker),
}

impl FileStep {
    fn of(files: &Files, part: Part, bark: &str) -> Result<Self, Unread> {
        let file = files.of(part);
        let is_other = |its: &Its| its.bark.as_deref().is_some_and(|its| its != bark);
        Ok(match files.lies(part)? {
            Lies::Nothing => Self::Add,
            Lies::Foreign => Self::Blocked(not_written(&file)),
            Lies::Own { its, .. } if its.is_now && !is_other(&its) => Self::Keep,
            // A file in the place of the link would come apart from what it leads to.
            Lies::Own { is_link: true, .. } => Self::Blocked(Blocker {
                what: format!("{} is a link", shown::path(&file)),
                then: format!("take it away{AGAIN}"),
            }),
            Lies::Own { its, .. } if is_other(&its) => {
                Self::Replace("starts another bark", "started another bark")
            }
            Lies::Own { .. } => Self::Replace("has an older text", "had an older text"),
        })
    }
}

/// What Hermes is to change in its settings.
#[derive(Clone, Copy, PartialEq)]
enum Step {
    TakeLines,
    Enable,
    RemoveServer,
}

impl Step {
    fn args(self) -> &'static [&'static str] {
        match self {
            Self::TakeLines => &["config", "set", LINES, "true"],
            Self::Enable => &["plugins", "enable", "bark"],
            Self::RemoveServer => &["mcp", "remove", "bark"],
        }
    }
}

/// What is to do, from one look at everything. Without an option it is shown, and `--write` carries it out, so the two
/// cannot say different things.
struct Plan {
    files: Files,
    hermes: Hermes,
    version: String,
    settings: Settings,
    bark: String,
    plugin: Vec<(Part, FileStep)>,
}

impl Plan {
    /// The error is what it could not read.
    fn of(files: Files, program: PathBuf, bark: String) -> Result<Self, String> {
        let folder = files.folder.clone();
        let hermes = Hermes { program, folder };
        let read = |why: Failed| why.and(NOTHING);
        let version = hermes.version().map_err(read)?;
        let settings = hermes.settings().map_err(read)?;
        let mut plugin = Vec::new();
        for part in PARTS {
            let step = FileStep::of(&files, part, &bark);
            plugin.push((part, step.map_err(|why| format!("{why}{NOTHING}"))?));
        }
        Ok(Self {
            files,
            hermes,
            version,
            settings,
            bark,
            plugin,
        })
    }

    fn entry(&self) -> Option<&hermes::Entry> {
        match &self.settings.server {
            Some(Server::Barks(entry)) => Some(entry),
            _ => None,
        }
    }

    /// Its user turned bark off in Hermes, in a sentence. That also holds for what bark would add now.
    fn off(&self) -> Option<String> {
        let file = self.files.settings();
        if self.settings.is_disabled {
            return Some(format!(
                "bark's plugin is turned off in Hermes: `plugins.disabled` in {file} names it. `hermes plugins enable bark` \
                turns it on.\n"
            ));
        }
        self.entry().filter(|entry| entry.is_off).map(|_| {
            format!(
                "bark is turned off in Hermes: so is the server `bark` in {file}. `bark setup hermes --remove` takes that \
                server out.\n"
            )
        })
    }

    /// Its user has said that Hermes takes no line from bark. Only `--wake` changes that.
    fn takes_no_lines(&self) -> bool {
        self.settings.takes_lines == Some(false)
    }

    /// Nobody has said yes or no to waking.
    fn is_unsaid(&self) -> bool {
        self.files.switch.is_unsaid() && !self.takes_no_lines()
    }

    /// Whether bark wakes once it is in, without an option.
    fn would_wake(&self) -> bool {
        !self.files.switch.stays_off() && !self.takes_no_lines()
    }

    fn has_plugin(&self) -> bool {
        let mut steps = self.plugin.iter();
        steps.all(|(_, step)| matches!(step, FileStep::Keep))
    }

    /// Each session gets bark's tools from the plugin, and from nothing else.
    fn is_in(&self) -> bool {
        self.has_plugin() && self.settings.is_enabled && self.settings.server.is_none()
    }

    /// Nothing is to do, also because its user turned it off. Then nothing is woken either, and they may want nothing of bark now.
    fn is_done(&self) -> bool {
        self.off().is_some() || (self.is_in() && !self.is_unsaid() && self.steps(false).is_empty())
    }

    /// In the order in which Hermes gets them. The server goes last, so that there is no moment without a bark.
    fn steps(&self, wake: bool) -> Vec<Step> {
        // Not where bark wakes nobody: it needs no right that it does not use.
        let takes = (wake || self.would_wake()) && self.settings.takes_lines != Some(true);
        let all = [
            (takes, Step::TakeLines),
            (!self.settings.is_enabled, Step::Enable),
            (self.settings.server.is_some(), Step::RemoveServer),
        ];
        all.into_iter()
            .filter_map(|(needs, step)| needs.then_some(step))
            .collect()
    }

    /// Whether anything is in the way, as far as that is seen without writing: of more than one thing the first. It is
    /// asked before the first change, and when the plan is only shown.
    fn can_be_done(&self) -> Result<(), String> {
        let major = self.version.split('.').next();
        if major
            .and_then(|it| it.parse().ok())
            .is_none_or(|it: u32| it < 1)
        {
            let what = format!(
                "bark's plugin needs Hermes 1.0 or newer, and this is {}",
                self.version
            );
            let then = format!("update Hermes{AGAIN}");
            return Err(Blocker { what, then }.refusal());
        }
        let file = self.files.settings();
        if let Some(Server::Foreign) = self.settings.server {
            return Err(not_barks(&file).refusal());
        }
        if let Some(entry) = self.entry()
            && let Some(more) = entry.more()
        {
            let takes = "`bark setup hermes --remove` takes it out";
            let then = match entry.has_rules() {
                true => format!(
                    "say under `approvals.tools` there which of bark's tools Hermes shall ask about or deny, such as \
                    `mcp__bark__send: ask`. That holds for the plugin too. Then {takes}{AGAIN}"
                ),
                false => format!("{takes}{AGAIN}"),
            };
            let what = format!(
                "the server `bark` in {file} has {more}, which bark's plugin would not keep"
            );
            return Err(Blocker { what, then }.refusal());
        }
        for (part, step) in &self.plugin {
            match step {
                FileStep::Keep => {}
                FileStep::Blocked(blocker) => return Err(blocker.refusal()),
                FileStep::Add | FileStep::Replace(..) => {
                    let can = can_write_beside(&self.files.of(*part));
                    can.map_err(|blocker| blocker.refusal())?;
                }
            }
        }
        Ok(())
    }

    /// Whether bark wakes a session, and what is missing if it would.
    fn waking(&self) -> String {
        let switch = &self.files.switch;
        let stands = switch.stands();
        if stands == Waking::On && self.off().is_some() {
            return format!(
                "Waking is turned on, in {}. bark is turned off in Hermes, so no session is woken.\n",
                switch.shown()
            );
        }
        if self.takes_no_lines() && !switch.stays_off() {
            return format!(
                "bark does not wake a session of Hermes: `{LINES}` in {} is `false`, so Hermes takes no line from bark. \
                `bark-hermes setup --write --wake` turns that on.\n",
                self.files.settings()
            );
        }
        switch.means(&stands)
    }

    /// When nothing is to do.
    fn already(&self) -> String {
        let off = self.off();
        let is_in = off.as_deref().unwrap_or("bark is already in Hermes.\n");
        format!("{is_in}{}", self.waking())
    }

    /// What `--write` would do, and how `setup` ends with that. What `--write` would refuse is refused here too: nobody
    /// shall say yes to a plan that then fails.
    fn shown(&self) -> Result<(String, u8), String> {
        if self.is_done() {
            return Ok((self.already(), NOTHING_TO_DO));
        }
        self.can_be_done()?;
        let steps = self.steps(false);
        let mut plan = match self.is_in() {
            true if self.is_unsaid() => {
                "bark is in Hermes, and nobody has said yet whether it may wake a session. Nothing has changed yet.\n"
                    .into()
            }
            true => "bark is in Hermes, but Hermes takes no line from it, so no session is woken. Nothing has changed yet.\n"
                .into(),
            false => {
                let needs = match self.has_plugin() {
                    true => "a change",
                    false => "a plugin",
                };
                format!(
                    "bark needs {needs} in Hermes. Nothing has changed yet.\n\n{}",
                    self.shows_plugin()
                )
            }
        };
        if !steps.is_empty() {
            plan += &format!(
                "\nHermes then changes its settings with commands of its own, in {}:\n\n",
                self.files.settings()
            );
            for step in steps {
                plan += &format!(
                    "- `hermes {}`{}\n",
                    shown::command(step.args()),
                    self.says(step)
                );
            }
        }
        if let Some(waits) = self.still_waits("have") {
            plan += &format!(
                "\n{waits} No session gets that one once the plugin is in. So first tell Hermes: \"Read your bark inbox.\"\n"
            );
        }
        plan += "\n";
        plan += &match self.would_wake() {
            true => self.files.switch.will_wake(),
            false => self.waking(),
        };
        Ok((plan, 0))
    }

    /// What is to say of mail in the mailbox of the server that goes: each session has its own with the plugin.
    fn still_waits(&self, have: &str) -> Option<String> {
        self.settings.server.as_ref()?;
        let names = shared_with_mail(HERMES.word);
        (!names.is_empty()).then(|| {
            format!(
                "Mail still waits in {}, a mailbox that all sessions of Hermes {have} together.",
                names.join(" and in ")
            )
        })
    }

    /// What a step is for, behind its command.
    fn says(&self, step: Step) -> String {
        match step {
            Step::TakeLines => " lets bark's plugin give Hermes a line, which starts a turn".into(),
            Step::Enable => " has Hermes load the plugin".into(),
            Step::RemoveServer => {
                let other = self.entry().filter(|entry| entry.command != self.bark);
                let starts = match other {
                    Some(_) => ", which starts another bark",
                    None => "",
                };
                format!(
                    " takes out the server `bark`{starts}. With it, each session would see two barks"
                )
            }
        }
    }

    /// What the files do, and what becomes of those that are there. Not the files themselves: they are longer than what
    /// `bark setup` takes from a part.
    fn shows_plugin(&self) -> String {
        let folder = shown::path(&self.files.plugin());
        if self.has_plugin() {
            return format!("The files of the plugin are there already, in {folder}.\n");
        }
        let mut plan = format!("It is two files in {folder}:\n\n");
        for (part, step) in &self.plugin {
            plan += match part {
                Part::Code => {
                    "- `__init__.py` gives each session the tools of bark, and starts a turn when mail comes"
                }
                Part::About => "- `plugin.yaml` tells Hermes what that is",
            };
            plan += &match step {
                FileStep::Keep => ". It is there already".into(),
                FileStep::Replace(now, _) => format!(
                    ". It would take the place of the one of bark that is there now, which {now}"
                ),
                _ => String::new(),
            };
            plan.push('\n');
        }
        plan + "\n`bark-hermes setup --files` shows them whole.\n"
    }

    /// Looks whether Hermes did that: its commands also end well when they did nothing.
    fn did(&mut self, steps: &[Step]) -> Result<(), Failed> {
        self.settings = self.hermes.settings()?;
        let is_still = |step: &&Step| match step {
            Step::TakeLines => self.settings.takes_lines != Some(true),
            Step::Enable => !self.settings.is_enabled || self.settings.is_disabled,
            Step::RemoveServer => self.settings.server.is_some(),
        };
        match steps.iter().find(is_still) {
            Some(step) => Err(format!(
                "`hermes {}` did not fail, but {} is as before",
                shown::command(step.args()),
                self.files.settings()
            )
            .into()),
            None => Ok(()),
        }
    }

    /// The plugin first, so that there is no moment in which a session has no bark. Waking comes last, when bark is in. It
    /// is turned on where nobody has said yes or no, or with `wake`.
    fn carry_out(mut self, wake: bool) -> Result<String, String> {
        if wake && let Some(why) = self.files.switch.stays() {
            return Err(format!("{} {why}{NOTHING}", self.files.switch.shown()));
        }
        let steps = self.steps(wake);
        if self.off().is_some() || (self.is_done() && steps.is_empty()) {
            let mut again = "";
            if wake {
                let turned = self.files.switch.turn(true);
                turned.map_err(|error| error.to_string())?;
                if self.off().is_none() {
                    again = AFTER_ITS_TURN;
                }
            }
            return Ok(format!("{}{again}", self.already()));
        }
        self.can_be_done()?;
        let was_in = self.is_in();
        let turns_on = self.is_unsaid();
        let mut said = match was_in {
            true => "bark is already in Hermes.\n".to_owned(),
            false => format!("bark is in Hermes now. {ONCE_STARTED}"),
        };
        let mut has_changed = false;
        let failed = |why: Failed, has_changed: bool| match has_changed {
            false => why.and(NOTHING),
            true => {
                why.and(". Only a part of bark is in Hermes: run `bark setup hermes --write` again")
            }
        };
        for (part, step) in &self.plugin {
            if matches!(step, FileStep::Keep) {
                continue;
            }
            let file = self.files.of(*part);
            put(&file, &text(*part, &self.bark), 0o600)
                .map_err(|why| failed(why.into(), has_changed))?;
            has_changed = true;
            if let FileStep::Replace(_, was) = step {
                said += &format!("It took the place of a file of bark that {was}.\n");
            }
        }
        let waits = self.still_waits("had");
        for (number, step) in steps.iter().enumerate() {
            // Until the plugin is in, a session has its bark from the server.
            if *step == Step::RemoveServer && number > 0 {
                let did = self.did(&steps[..number]);
                did.map_err(|why| failed(why, true))?;
            }
            let done = self.hermes.does(step.args());
            done.map_err(|why| failed(why, has_changed))?;
            has_changed = true;
        }
        if steps.contains(&Step::RemoveServer) {
            let other = self.entry().is_some_and(|entry| entry.command != self.bark);
            let started = if other {
                ", which started another bark,"
            } else {
                ""
            };
            said += &format!(
                "The server `bark`{started} is gone from {}: the plugin does its work.\n",
                self.files.settings()
            );
            // Unless the next look says otherwise.
            self.settings.server = None;
        }
        // Also with what fails from here on: without that server the next setup does not know of it any more.
        let waits = waits.map(|waits| {
            format!(
                "{waits} A Hermes that still runs may still read it: before you start it again, tell it: \"Read your bark inbox.\" After \
                that, no session gets that mailbox, and only whoever sent the mail can send it again: `bark log` names them."
            )
        });
        let with_mail = |why: String| match &waits {
            Some(waits) => format!("{}\n{waits}", why.trim_end()),
            None => why,
        };
        if !steps.is_empty() {
            let did = self.did(&steps);
            let is_out = self.settings.server.is_none();
            did.map_err(|why| {
                let why = failed(why, true);
                if is_out { with_mail(why) } else { why }
            })?;
        }
        if let Some(waits) = &waits {
            said += &format!("{waits}\n");
        }
        let switch = &self.files.switch;
        let turned = match wake {
            true => switch.turn(true),
            false if turns_on => switch.turn_on_if_unsaid(),
            false => Ok(()),
        };
        turned.map_err(|error| {
            with_mail(format!("bark is in Hermes, but wakes no session: {error}"))
        })?;
        said += &self.waking();
        if was_in && switch.stands() == Waking::On {
            said += match steps.is_empty() {
                true => AFTER_ITS_TURN,
                false => ONCE_STARTED,
            };
        }
        Ok(said)
    }
}
