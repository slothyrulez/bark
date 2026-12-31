use std::ffi::OsString;
use std::fmt;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;

/// Where the node keeps its things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    pub config: PathBuf,
    pub data: PathBuf,
    /// For the socket.
    pub runtime: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum FolderError {
    #[error("BARK_CONFIG_DIR, BARK_DATA_DIR and BARK_RUNTIME_DIR must be different folders")]
    Shared,
    #[error("{0} must be an absolute path")]
    NotAbsolute(&'static str),
    #[error("{0} is not set, and neither is the variable it normally comes from ({1})")]
    Unknown(&'static str, &'static str),
    #[error("{} belongs to another user", crate::shown::path(.0))]
    NotOurs(PathBuf),
    #[error("other users can write to {}", crate::shown::path(.0))]
    Writable(PathBuf),
    #[error("cannot use {}: {source}", crate::shown::path(path))]
    Io { path: PathBuf, source: io::Error },
}

/// A folder or file that other users of this machine can open. Whoever a file belongs to always can.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exposed {
    pub path: PathBuf,
    pub mode: u32,
    pub is_ours: bool,
}

impl fmt::Display for Exposed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Quoted and escaped: someone else may have chosen the name.
        let Self {
            path,
            mode,
            is_ours,
        } = self;
        match (mode & 0o077 != 0, is_ours) {
            (_, true) => write!(f, "other users can open {path:?} (mode {mode:o})"),
            (false, false) => write!(f, "{path:?} belongs to another user (mode {mode:o})"),
            (true, false) => write!(
                f,
                "other users can open {path:?} (mode {mode:o}), and it belongs to one of them"
            ),
        }
    }
}

/// The user's folder there, where systemd puts it. Some agents start bark without the variable that names
/// it, such as Codex. Only if nobody else can open it.
pub fn runtime_in(users: &Path) -> Option<PathBuf> {
    let user = rustix::process::getuid().as_raw();
    let path = users.join(user.to_string());
    let its = fs::symlink_metadata(&path).ok()?;
    let is_private = its.is_dir() && its.uid() == user && its.mode() & 0o077 == 0;
    is_private.then_some(path)
}

/// XDG says that a relative path is ignored. That includes an empty one.
fn absolute(env: impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    env(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

fn home(env: impl Fn(&str) -> Option<OsString>, rest: &str) -> Option<PathBuf> {
    absolute(env, "HOME").map(|home| home.join(rest))
}

fn folder(
    env: impl Fn(&str) -> Option<OsString>,
    own: &'static str,
    xdg: &str,
    usual: Option<PathBuf>,
    source: &'static str,
) -> Result<PathBuf, FolderError> {
    match env(own).map(PathBuf::from) {
        Some(path) if path.is_absolute() => Ok(path),
        Some(_) => Err(FolderError::NotAbsolute(own)),
        None => match absolute(env, xdg).or(usual) {
            Some(path) => Ok(path.join("bark")),
            None => Err(FolderError::Unknown(own, source)),
        },
    }
}

impl Folders {
    /// From environment variables: bark's own, otherwise the XDG ones.
    pub fn locate(env: impl Fn(&str) -> Option<OsString>) -> Result<Self, FolderError> {
        let folder = |own, xdg, usual, source| folder(&env, own, xdg, usual, source);
        let home = |rest| home(&env, rest);
        let folders = Self {
            config: folder(
                "BARK_CONFIG_DIR",
                "XDG_CONFIG_HOME",
                home(".config"),
                "HOME",
            )?,
            data: Self::data(&env)?,
            runtime: folder(
                "BARK_RUNTIME_DIR",
                "XDG_RUNTIME_DIR",
                // A Mac has none. Not its temporary folder: hooks and sessions may be given others.
                match cfg!(target_os = "macos") {
                    true => home(".local/state"),
                    false => runtime_in(Path::new("/run/user")),
                },
                "XDG_RUNTIME_DIR",
            )?,
        };
        if folders.config == folders.data {
            return Err(FolderError::Shared);
        }
        Ok(folders)
    }

    /// Only the one for data, for whoever needs no other.
    pub fn data(env: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf, FolderError> {
        let usual = home(&env, ".local/share");
        folder(&env, "BARK_DATA_DIR", "XDG_DATA_HOME", usual, "HOME")
    }

    pub fn database(&self) -> PathBuf {
        self.data.join("bark.db")
    }

    /// For the files of messages that have arrived. Sessions may read what is in it, so nothing else is.
    pub fn files(&self) -> PathBuf {
        Self::received_in(&self.data)
    }

    /// For those that are not whole yet.
    pub fn half_files(&self) -> PathBuf {
        self.data.join("half")
    }

    /// The files that other agents sent, and nothing else: agent programs are told that their sessions may read all of it.
    pub fn received_in(data: &Path) -> PathBuf {
        data.join("files")
    }

    /// Of a node in the background.
    pub fn log(&self) -> PathBuf {
        self.data.join("node.log")
    }

    /// A log that was full when the node started.
    pub fn old_log(&self) -> PathBuf {
        self.data.join("node.log.old")
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime.join("node.sock")
    }

    /// Makes the folders that are missing, and reports the folders and files in them that other users
    /// can open. It changes nothing that exists. A folder they can write to is an error.
    pub fn prepare(&self) -> Result<Vec<Exposed>, FolderError> {
        let mut found = Vec::new();
        let mut known = Vec::new();
        for folder in [&self.config, &self.data, &self.runtime] {
            let failed = |source| FolderError::Io {
                path: folder.clone(),
                source,
            };
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(folder)
                .map_err(failed)?;
            let metadata = fs::metadata(folder).map_err(failed)?;
            // Not by their paths, because one may be a link to another.
            let which = (metadata.dev(), metadata.ino());
            if known.contains(&which) {
                return Err(FolderError::Shared);
            }
            known.push(which);
            if !ours(&metadata) {
                return Err(FolderError::NotOurs(folder.clone()));
            }
            if metadata.mode() & 0o022 != 0 {
                return Err(FolderError::Writable(folder.clone()));
            }
            found.extend(exposed(folder, &metadata));
            found.extend(exposed_files(folder).map_err(failed)?);
        }
        Ok(found)
    }
}

fn exposed_files(folder: &Path) -> io::Result<Vec<Exposed>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        // Of the file behind a link. It may lead nowhere, or be deleted meanwhile.
        let metadata = match fs::metadata(entry.path()) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            metadata => metadata?,
        };
        if metadata.is_file() {
            found.extend(exposed(&entry.path(), &metadata));
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

fn exposed(path: &Path, metadata: &Metadata) -> Option<Exposed> {
    let (mode, is_ours) = (metadata.mode() & 0o777, ours(metadata));
    (mode & 0o077 != 0 || !is_ours).then(|| Exposed {
        path: path.into(),
        mode,
        is_ours,
    })
}

/// Opens a file to read and write, and makes it if it is missing, for this user only. A link is
/// refused, and so is a file that other users can open or that belongs to one of them.
pub fn open_private(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(OFlags::NOFOLLOW.bits() as i32)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("this is not a file"));
    }
    if !ours(&metadata) || metadata.mode() & 0o077 != 0 {
        let reason = "other users can open this file, or it belongs to one of them";
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
    }
    Ok(file)
}

fn ours(metadata: &Metadata) -> bool {
    metadata.uid() == rustix::process::geteuid().as_raw()
}
