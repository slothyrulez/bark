use std::collections::BTreeMap;
use std::fs::{File, Metadata};
use std::io::{self, Read as _};
use std::os::fd::AsFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use bark_proto::is_hard_to_read;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, open, openat, statat};
use rustix::io::Errno;
use rustix::process::getuid;

use crate::offer::{Count, Together, folded};
use crate::{Fault, FileName, FileNameError, Limits, Refusal};

/// What happens with a link inside a folder that is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Links {
    /// It refuses the whole send.
    #[default]
    Refuse,
    /// It is not sent, and told.
    LeaveOut,
}

/// What may be sent, as values: the user's choice, not this crate's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rules {
    pub limits: Limits,
    /// How many files and folders are looked at, also those that are left out.
    pub entries: usize,
    /// Nothing in these folders is sent: bark's own.
    pub own: Vec<PathBuf>,
    /// A session that works in one of these folders, or above one, sends no files. At first it is the user's home.
    /// If none of them can be found nothing is sent, unless the list is empty.
    pub too_wide: Vec<PathBuf>,
    /// A file or folder with one of these names refuses the whole send. Large and small letters are the same.
    pub refused: Vec<String>,
    /// A file or folder with one of these names is not sent, and told. Whoever asks for it by its own path is
    /// refused.
    pub left_out: Vec<String>,
    /// Whether files and folders are sent whose name begins with a dot. If not, it is as if they were in `left_out`.
    /// The folder that the session works in may have any name.
    pub hidden: bool,
    pub links: Links,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            limits: Limits::default(),
            entries: 10_000,
            own: Vec::new(),
            too_wide: homes(),
            refused: Vec::new(),
            left_out: Vec::new(),
            hidden: false,
            links: Links::default(),
        }
    }
}

/// A file that may be sent, as it was when the folder was walked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub name: FileName,
    pub bytes: u64,
}

pub struct Walked {
    /// In the order of their names.
    pub files: Vec<Seen>,
    /// What was not sent although its folder was: links, names that are left out or that some agents cannot read, folders
    /// without a file.
    pub left_out: Vec<String>,
}

/// A file with the BLAKE3 hash of what is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: FileName,
    pub bytes: u64,
    pub hash: [u8; 32],
}

pub struct Listed {
    pub files: Vec<Found>,
    pub left_out: Vec<String>,
}

/// Which folder it is, whatever its path is. Once it is deleted, a new one may get the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderId {
    pub disk: u64,
    pub number: u64,
}

impl FolderId {
    /// The one at this path now, also through a link.
    pub fn of(path: &Path) -> io::Result<Self> {
        Ok(Self::from(&path.metadata()?))
    }
}

impl From<&Metadata> for FolderId {
    fn from(it: &Metadata) -> Self {
        Self {
            disk: it.dev(),
            number: it.ino(),
        }
    }
}

/// The folder that a session works in, held open: it stays this one, whatever is put at its path later.
///
/// Everything in it is opened from here on, one part of its path after the other, and no part may be a link.
/// So nothing outside is reached, also when somebody changes the folder at that moment.
pub struct Folder {
    root: File,
    /// How its path may be written: as the session has it, and without links.
    paths: [PathBuf; 2],
    own: Vec<FolderId>,
    rules: Rules,
}

impl Folder {
    pub fn open(path: &Path, mut rules: Rules) -> Result<Self, Refusal> {
        let failed = |error: io::Error| Refusal::from(fault(&error));
        let real = path.canonicalize().map_err(failed)?;
        let flags = [OFlags::NOFOLLOW, OFlags::DIRECTORY, OFlags::CLOEXEC];
        let flags = flags.into_iter().collect();
        let root = match open(&real, flags, Mode::empty()) {
            Ok(root) => File::from(root),
            Err(Errno::NOTDIR) => return Err(Fault::Special.into()),
            Err(error) => return Err(failed(error.into())),
        };
        // From here on it is asked what was opened. At its path there may be another one by now.
        let above = above_open(&root).map_err(failed)?;

        // One that is not from the top on is another one for each program.
        let is_there = |wide: &&PathBuf| wide.is_absolute() && wide.is_dir();
        let mut too_wide = rules.too_wide.iter().filter(is_there).peekable();
        if too_wide.peek().is_none() && !rules.too_wide.is_empty() {
            return Err(Fault::NoHome.into());
        }
        for wide in too_wide {
            let ids = with_above(wide).map_err(failed)?;
            if above.first().is_some_and(|root| ids.contains(root)) {
                return Err(Fault::TooWide.into());
            }
        }
        let mut own = Vec::new();
        for path in &rules.own {
            match path.metadata() {
                Ok(it) => own.push(FolderId::from(&it)),
                // A folder that is not there holds nothing. One that cannot be looked at might.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(failed(error)),
            }
        }
        if above.iter().any(|above| own.contains(above)) {
            return Err(Fault::Own.into());
        }
        for name in rules.refused.iter_mut().chain(&mut rules.left_out) {
            *name = folded(name);
        }
        Ok(Self {
            root,
            paths: [path.to_owned(), real],
            own,
            rules,
        })
    }

    /// Of the one that is open, and not of what is at its path now.
    pub fn id(&self) -> Result<FolderId, Refusal> {
        let is = self.root.metadata();
        is.map(|it| FolderId::from(&it))
            .map_err(|error| fault(&error).into())
    }

    /// Finds the files. Each path is one of a file or a folder, from this folder on or from the root of the disk.
    pub fn walk(&self, paths: &[impl AsRef<str>]) -> Result<Walked, Refusal> {
        let mut walk = Walk {
            folder: self,
            entries: 0,
            count: Count::default(),
            files: BTreeMap::new(),
            left_out: Vec::new(),
        };
        for path in paths {
            walk.path(path.as_ref())?;
        }
        walk.end()
    }

    /// Opens one of them. It may have become something else since, and whoever reads it has to check that.
    pub fn read(&self, file: &Seen) -> Result<File, Refusal> {
        let name = file.name.as_str();
        self.allows(name)?;
        match self.reach(name)? {
            Thing::File(open, _) => Ok(open),
            Thing::Folder(_) => Err(Refusal::new(Fault::Changed, name)),
        }
    }

    /// Reads one of them. It may have become something else since.
    pub fn hash(&self, file: &Seen) -> Result<[u8; 32], Refusal> {
        let refused = |fault| Refusal::new(fault, file.name.as_str());
        let mut hasher = blake3::Hasher::new();
        // One byte more than there should be, and never on and on behind somebody who writes.
        let most = file.bytes.saturating_add(1);
        let read = hasher.update_reader(self.read(file)?.take(most));
        read.map_err(|error| refused(fault(&error)))?;
        match hasher.count() == file.bytes {
            true => Ok(*hasher.finalize().as_bytes()),
            false => Err(refused(Fault::Changed)),
        }
    }

    /// Finds the files and reads each.
    pub fn list(&self, paths: &[impl AsRef<str>]) -> Result<Listed, Refusal> {
        let Walked { files, left_out } = self.walk(paths)?;
        let files = files.into_iter().map(|seen| {
            Ok(Found {
                hash: self.hash(&seen)?,
                name: seen.name,
                bytes: seen.bytes,
            })
        });
        Ok(Listed {
            files: files.collect::<Result<_, Refusal>>()?,
            left_out,
        })
    }

    /// A path as the session writes it, as a name below this folder: empty for the folder itself.
    fn below(&self, path: &str) -> Result<String, Refusal> {
        let refused = |fault| Refusal::new(fault, path);
        let mut rest = Path::new(path);
        if path.is_empty() {
            return Err(refused(Fault::Missing));
        }
        if rest.is_absolute() {
            let known = self.paths.iter();
            let below = known.filter_map(|root| rest.strip_prefix(root).ok()).next();
            rest = below.ok_or_else(|| refused(Fault::Outside))?;
        }
        let mut parts = Vec::new();
        for part in rest.components() {
            match part {
                Component::CurDir => {}
                Component::Normal(part) => parts.push(part.to_str().unwrap_or_default()),
                _ => return Err(refused(Fault::Outside)),
            }
        }
        Ok(parts.join("/"))
    }

    /// Opens what has this name, from the folder on. A fault is told of the part that has it.
    fn reach(&self, name: &str) -> Result<Thing, Refusal> {
        let root = self.root.try_clone();
        let root = root.map_err(|error| Refusal::new(fault(&error), name))?;
        let mut here = Thing::Folder(root);
        for (part, so_far) in parts(name) {
            let Thing::Folder(folder) = here else {
                return Err(Refusal::new(Fault::Missing, name));
            };
            let told = |fault| Refusal::new(fault, so_far);
            here = self.open_in(&folder, part).map_err(told)?;
        }
        Ok(here)
    }

    /// Opens one thing in an open folder.
    fn open_in(&self, folder: &File, name: &str) -> Result<Thing, Fault> {
        // Looked at first: to open a device can do something, and a socket cannot be opened.
        let kind = kind(folder, name)?;
        let only = match kind {
            FileType::RegularFile => OFlags::empty(),
            FileType::Directory => OFlags::DIRECTORY,
            FileType::Symlink => return Err(Fault::Link),
            _ => return Err(Fault::Special),
        };
        // It may be another thing by now. A pipe must not hold it up, and a link is not followed.
        let flags = [
            OFlags::RDONLY,
            OFlags::NOFOLLOW,
            OFlags::NONBLOCK,
            OFlags::NOCTTY,
            OFlags::CLOEXEC,
            only,
        ];
        let flags = flags.into_iter().collect();
        let open = match openat(folder, name, flags, Mode::empty()) {
            Ok(open) => File::from(open),
            Err(Errno::LOOP | Errno::NOTDIR | Errno::NXIO) => return Err(Fault::Changed),
            Err(error) => return Err(fault(&error.into())),
        };
        let is = open.metadata().map_err(|error| fault(&error))?;
        if is.is_dir() {
            match self.own.contains(&FolderId::from(&is)) {
                true => Err(Fault::Own),
                false => Ok(Thing::Folder(open)),
            }
        } else if is.is_file() {
            Ok(Thing::File(open, is.len()))
        } else {
            Err(Fault::Special)
        }
    }

    /// Whether the rules let this be sent, for something that was asked for: then nothing is left out in silence.
    fn allows(&self, name: &str) -> Result<(), Refusal> {
        for (part, so_far) in parts(name) {
            let fault = match self.rule(part) {
                Rule::Sent => continue,
                Rule::Hidden => Fault::Hidden,
                Rule::Refused | Rule::LeftOut => Fault::NotSent,
            };
            return Err(Refusal::new(fault, so_far));
        }
        Ok(())
    }

    /// What the rules say of a name in a folder.
    fn rule(&self, part: &str) -> Rule {
        let part = folded(part);
        if self.rules.refused.contains(&part) {
            Rule::Refused
        } else if self.rules.left_out.contains(&part) {
            Rule::LeftOut
        } else if part.starts_with('.') && !self.rules.hidden {
            Rule::Hidden
        } else {
            Rule::Sent
        }
    }
}

/// What was opened. A file has its size at that moment.
enum Thing {
    File(File, u64),
    Folder(File),
}

enum Rule {
    Sent,
    Refused,
    LeftOut,
    Hidden,
}

struct Walk<'a> {
    folder: &'a Folder,
    entries: usize,
    count: Count,
    files: BTreeMap<FileName, u64>,
    left_out: Vec<String>,
}

impl Walk<'_> {
    /// One of the paths that were asked for. Whoever names a thing wants it, so here nothing is left out.
    fn path(&mut self, path: &str) -> Result<(), Refusal> {
        let name = self.folder.below(path)?;
        if !name.is_empty() {
            // It may be a folder. A file is looked at once more.
            fits_a_folder(&name).map_err(|error| Refusal::new(error, &name))?;
        }
        self.folder.allows(&name)?;
        let thing = self.folder.reach(&name)?;
        self.look(&name)?;
        match thing {
            Thing::File(_, bytes) => self.file(&name, bytes),
            Thing::Folder(_) => {
                self.all_in(&name)?;
                // Also when all of it was asked for before.
                match self.has_below(&name) {
                    true => Ok(()),
                    false => Err(Refusal::new(Fault::Nothing, path)),
                }
            }
        }
    }

    /// Goes through a folder and all folders in it. Only one is open at a time, however deep it goes.
    fn all_in(&mut self, name: &str) -> Result<(), Refusal> {
        let mut open = vec![name.to_owned()];
        while let Some(name) = open.pop() {
            let Thing::Folder(folder) = self.folder.reach(&name)? else {
                return Err(Refusal::new(Fault::Changed, name));
            };
            let parts = self.parts(&folder, &name)?;
            if parts.is_empty() {
                self.left_out.push(name);
                continue;
            }
            let mut folders = Vec::new();
            for part in parts {
                let whole = joined(&name, &part);
                // All of them, before they are kept: a folder has no end that is known.
                self.look(&whole)?;
                let refused = |fault| Refusal::new(fault, &whole);
                match self.folder.rule(&part) {
                    Rule::Refused => return Err(refused(Fault::NotSent)),
                    Rule::LeftOut | Rule::Hidden => {
                        self.left_out.push(whole);
                        continue;
                    }
                    Rule::Sent if is_hard_to_read(&joined(&part, "x")) => {
                        self.left_out.push(whole);
                        continue;
                    }
                    Rule::Sent => {}
                }
                match self.folder.open_in(&folder, &part) {
                    Ok(Thing::Folder(_)) => {
                        // As for a file in it. It may have none, and then nobody else would look at its name.
                        fits_a_folder(&whole).map_err(|error| Refusal::new(error, &whole))?;
                        folders.push(whole);
                    }
                    Ok(Thing::File(..)) if is_hard_to_read(&part) => self.left_out.push(whole),
                    Ok(Thing::File(_, bytes)) => self.file(&whole, bytes)?,
                    Err(Fault::Link) if self.folder.rules.links == Links::LeaveOut => {
                        self.left_out.push(whole);
                    }
                    Err(fault) => return Err(refused(fault)),
                }
            }
            open.extend(folders.into_iter().rev());
        }
        Ok(())
    }

    /// The names in a folder, in order. It is not read further than the walk may go.
    fn parts(&self, folder: &File, name: &str) -> Result<Vec<String>, Refusal> {
        let failed = |error: Errno| Refusal::new(fault(&error.into()), name);
        let most = self.folder.rules.entries;
        let mut parts = Vec::new();
        for entry in Dir::read_from(folder).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let part = match entry.file_name().to_str() {
                Ok("." | "..") => continue,
                Ok(part) => part,
                Err(_) => {
                    let part = entry.file_name().to_string_lossy();
                    return Err(Refusal::new(FileNameError::NotText, joined(name, &part)));
                }
            };
            if self.entries + parts.len() >= most {
                return Err(Refusal::new(Fault::TooMuchToWalk { most }, name));
            }
            parts.push(part.to_owned());
        }
        parts.sort_unstable();
        Ok(parts)
    }

    fn look(&mut self, name: &str) -> Result<(), Refusal> {
        let most = self.folder.rules.entries;
        self.entries += 1;
        match self.entries > most {
            true => Err(Refusal::new(Fault::TooMuchToWalk { most }, name)),
            false => Ok(()),
        }
    }

    fn file(&mut self, name: &str, bytes: u64) -> Result<(), Refusal> {
        let refused = |fault| Refusal::new(fault, name);
        let name = name
            .parse()
            .map_err(|error: FileNameError| refused(error.into()))?;
        if self.files.contains_key(&name) {
            return Ok(());
        }
        self.count
            .add(name.as_str(), bytes, &self.folder.rules.limits)
            .map_err(refused)?;
        self.files.insert(name, bytes);
        Ok(())
    }

    fn has_below(&self, folder: &str) -> bool {
        let start = joined(folder, "");
        self.files
            .keys()
            .any(|name| name.as_str().starts_with(&start))
    }

    fn end(mut self) -> Result<Walked, Refusal> {
        if self.files.is_empty() {
            return Err(Fault::Nothing.into());
        }
        self.left_out.sort_unstable();
        self.left_out.dedup();
        // As the other side will do it.
        let mut together = Together::default();
        for name in self.files.keys() {
            together
                .add(name, &self.folder.rules.limits)
                .map_err(|fault| Refusal::new(fault, name.as_str()))?;
        }
        Ok(Walked {
            files: self
                .files
                .into_iter()
                .map(|(name, bytes)| Seen { name, bytes })
                .collect(),
            left_out: self.left_out,
        })
    }
}

/// Whether files in a folder with this name may be sent. It may be called like a device of Windows, a file may not.
fn fits_a_folder(name: &str) -> Result<(), FileNameError> {
    match name.parse::<FileName>() {
        Err(FileNameError::HardToRead) if !is_hard_to_read(&joined(name, "x")) => Ok(()),
        other => other.map(drop),
    }
}

/// Each part of a name, and the name up to it. None for the folder that is walked, whose name is empty.
pub(crate) fn parts(name: &str) -> impl Iterator<Item = (&str, &str)> {
    let ends = name.match_indices('/').map(|(end, _)| end);
    let so_far = ends.chain([name.len()]).map(|end| &name[..end]);
    let parts = name.split('/').zip(so_far);
    parts.filter(|(part, _)| !part.is_empty())
}

/// The folders that a name goes through.
pub(crate) fn above(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices('/').map(|(end, _)| &name[..end])
}

fn joined(folder: &str, part: &str) -> String {
    match folder {
        "" => part.to_owned(),
        _ => format!("{folder}/{part}"),
    }
}

/// What is there now, and not what a link leads to.
fn kind(folder: &File, name: &str) -> Result<FileType, Fault> {
    let is = statat(folder.as_fd(), name, AtFlags::SYMLINK_NOFOLLOW);
    let is = is.map_err(|error| fault(&error.into()))?;
    Ok(FileType::from_raw_mode(is.st_mode))
}

/// The home folder as the user has it set, and as the system knows it: the first one may be wrong. If there is none, then
/// a folder without a name, and that is never found.
fn homes() -> Vec<PathBuf> {
    let user = getuid().as_raw().to_string();
    let known = std::fs::read("/etc/passwd").unwrap_or_default();
    let known = String::from_utf8_lossy(&known);
    let known = known.lines().find_map(|line| {
        let mut fields = line.split(':');
        (fields.nth(2)? == user).then(|| fields.nth(2).map(PathBuf::from))?
    });
    let set = std::env::home_dir().unwrap_or_default();
    [set].into_iter().chain(known).collect()
}

/// A folder, and those above it, by its path.
fn with_above(path: &Path) -> io::Result<Vec<FolderId>> {
    let path = path.canonicalize()?;
    let folders = path.ancestors();
    folders
        .map(|it| Ok(FolderId::from(&it.metadata()?)))
        .collect()
}

/// An open folder, and those above it, wherever it is by now.
fn above_open(folder: &File) -> io::Result<Vec<FolderId>> {
    let mut ids: Vec<FolderId> = Vec::new();
    let mut path = ".".to_owned();
    loop {
        let is = statat(folder, &path, AtFlags::empty())?;
        // Their types are not the same on each system.
        #[allow(clippy::unnecessary_cast)]
        let id = FolderId {
            disk: is.st_dev as u64,
            number: is.st_ino as u64,
        };
        // Above the last one there is only itself.
        if ids.last() == Some(&id) {
            return Ok(ids);
        }
        ids.push(id);
        path.push_str("/..");
    }
}

fn fault(error: &io::Error) -> Fault {
    match error.kind() {
        io::ErrorKind::NotFound => Fault::Missing,
        kind => Fault::Unreadable(kind),
    }
}
