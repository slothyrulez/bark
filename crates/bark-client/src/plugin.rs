//! A plugin for an agent program: more than one file, all of them bark's alone, in a folder of their own.

use std::path::PathBuf;

use crate::own::{FileStep, Lies, Texts};
use crate::setup::{Unread, can_write_beside, put};
use crate::shown;

pub struct PluginFile {
    pub name: &'static str,
    /// What it is for, after its name in a sentence.
    pub does: &'static str,
    pub texts: Texts,
}

pub struct Plugin {
    pub folder: PathBuf,
    /// In the order in which they are written.
    pub files: &'static [PluginFile],
}

impl Plugin {
    pub fn path(&self, file: &PluginFile) -> PathBuf {
        self.folder.join(file.name)
    }

    /// What lies in the place of one of them.
    pub fn lies(&self, file: &PluginFile) -> Result<Lies, Unread> {
        file.texts.lies(&self.path(file))
    }

    /// All of them whole, as they are written for this bark.
    pub fn whole(&self, bark: &str) -> String {
        let whole = |file: &PluginFile| {
            let path = shown::path(&self.path(file));
            format!("{path}:\n\n{}", file.texts.render(bark))
        };
        self.files.iter().map(whole).collect::<Vec<_>>().join("\n")
    }

    /// What is to do for this bark. The error is what cannot be read.
    pub fn plan(&self, bark: &str) -> Result<PluginPlan, Unread> {
        let step = |file: &'static PluginFile| -> Result<_, Unread> {
            let path = self.path(file);
            let step = FileStep::of(&path, self.lies(file)?, bark);
            Ok((file, path, step))
        };
        Ok(PluginPlan {
            bark: bark.into(),
            steps: self.files.iter().map(step).collect::<Result<_, _>>()?,
        })
    }
}

/// From one look at all files.
pub struct PluginPlan {
    bark: String,
    steps: Vec<(&'static PluginFile, PathBuf, FileStep)>,
}

/// One of the files could not be written.
#[derive(Debug, PartialEq, Eq)]
pub struct Stopped {
    pub why: String,
    /// One before it was.
    pub has_changed: bool,
}

impl PluginPlan {
    /// Nothing is to do.
    pub fn is_there(&self) -> bool {
        let mut steps = self.steps.iter();
        steps.all(|(.., step)| matches!(step, FileStep::Keep))
    }

    /// The error is the first thing that is in the way, as far as that is seen without writing.
    pub fn can_be_done(&self) -> Result<(), String> {
        for (_, path, step) in &self.steps {
            match step {
                FileStep::Keep => {}
                FileStep::Blocked(blocker) => return Err(blocker.refusal()),
                FileStep::Add | FileStep::Replace(..) => {
                    can_write_beside(path).map_err(|blocker| blocker.refusal())?;
                }
            }
        }
        Ok(())
    }

    /// A line for each file: what it does, and what becomes of the one that is there.
    pub fn shown(&self) -> String {
        let line = |(file, _, step): &(&PluginFile, PathBuf, FileStep)| {
            let then = match step {
                FileStep::Keep => ". It is there already".into(),
                FileStep::Replace(now, _) => format!(
                    ". It would take the place of the one of bark that is there now, which {now}"
                ),
                _ => String::new(),
            };
            format!("- `{}` {}{then}\n", file.name, file.does)
        };
        self.steps.iter().map(line).collect()
    }

    /// Writes what is not there, and says of what it took the place.
    pub fn carry_out(&self) -> Result<String, Stopped> {
        let mut said = String::new();
        let mut has_changed = false;
        for (file, path, step) in &self.steps {
            if matches!(step, FileStep::Keep) {
                continue;
            }
            let put = put(path, &file.texts.render(&self.bark), 0o600);
            put.map_err(|why| Stopped { why, has_changed })?;
            has_changed = true;
            if let FileStep::Replace(_, was) = step {
                said += &format!("It took the place of a file of bark that {was}.\n");
            }
        }
        Ok(said)
    }
}
