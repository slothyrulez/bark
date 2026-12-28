use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Write as _};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use bark_proto::MessageId;
use rustix::fs::{AtFlags, Mode, OFlags, fchmod, fstatvfs, fsync, mkdirat, openat, unlinkat};
use rustix::io::Errno;

use crate::folder::{above, parts};
use crate::{Fault, FileName, Folder, Found, Limits, Refusal, Rules, check};

/// How much is read and written at once, whatever size a file has.
const PIECE: usize = 131_072;

/// The folder for all files that arrive. Each message has a folder of its own in it, by its id, and that is
/// there only when all of its files are whole. What is not whole yet lies in another folder, `half`: whoever may read
/// what has arrived may not see it before.
///
/// One node uses it at a time.
pub struct Received {
    root: PathBuf,
    half: PathBuf,
}

impl Received {
    /// Makes both folders if they are not there. Only the user may look into them. They have to be on one disk.
    pub fn open(root: &Path, half: &Path) -> Result<Self, Refusal> {
        let made = |folder: &Path| {
            let made = make_private(folder).and_then(|()| folder.canonicalize());
            made.map_err(|error| unwritten(&error))
        };
        Ok(Self {
            root: made(root)?,
            half: made(half)?,
        })
    }

    /// Begins to take the files of a message, or goes on after a stop. What lies there is read and checked again.
    /// Nothing is made for an offer that is refused. `leave_free` is how many bytes the disk keeps.
    ///
    /// Files that are in their place already are only looked at. If they are not as they were offered, somebody
    /// worked with them: that is a refusal, and they stay.
    pub fn begin(
        &self,
        id: &MessageId,
        files: Vec<Found>,
        limits: &Limits,
        leave_free: u64,
    ) -> Result<Taking, Refusal> {
        let offered = files.iter().map(|file| (file.name.as_str(), file.bytes));
        check(offered, limits)?;
        let (whole, half) = (self.whole(id), self.half(id));
        if is_there(&whole)? {
            return match looked_at(&whole, &files) {
                Some(there) if there.iter().all(|there| *there) => Ok(Taking {
                    root: self.root.clone(),
                    half: self.half.clone(),
                    files,
                    there,
                    at: None,
                    whole,
                }),
                _ => Err(Fault::Taken.into()),
            };
        }
        let there = match is_there(&half)? {
            true => looked_at(&half, &files),
            false => None,
        };
        // Whatever else is in it would arrive too, so then it begins anew.
        let there = match there {
            Some(there) => there,
            None => {
                remove(&half)?;
                vec![false; files.len()]
            }
        };
        let missing = || files.iter().zip(&there).filter(|(_, there)| !**there);
        let need: u64 = missing().map(|(file, _)| file.bytes).sum();
        let disk = File::open(&self.root).and_then(|root| Ok(fstatvfs(root)?));
        let disk = disk.map_err(|error| unwritten(&error))?;
        if need > 0 && need.saturating_add(leave_free) > disk.f_bavail.saturating_mul(disk.f_frsize)
        {
            return Err(Fault::NoRoom.into());
        }
        let made = make_private(&half).and_then(|()| File::open(&half));
        let at = made.map_err(|error| unwritten(&error))?;
        for (file, _) in missing() {
            // One that is not whole, if it is there.
            let name = file.name.as_str();
            match unlinkat(&at, name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(error) => return Err(Refusal::new(unwritable(&error.into()), name)),
            }
        }
        Ok(Taking {
            root: self.root.clone(),
            half: self.half.clone(),
            files,
            there,
            at: Some(at),
            whole,
        })
    }

    /// The messages that were begun and are not whole.
    pub fn halves(&self) -> Result<Vec<MessageId>, Refusal> {
        let read = || {
            let mut halves = Vec::new();
            for entry in fs::read_dir(&self.half)? {
                let name = entry?.file_name();
                halves.extend(
                    name.to_str()
                        .and_then(|name| name.parse::<MessageId>().ok()),
                );
            }
            Ok(halves)
        };
        read().map_err(|error: io::Error| Fault::Unreadable(error.kind()).into())
    }

    /// Deletes the files of a message, whole or not. It is no fault if there are none.
    pub fn remove(&self, id: &MessageId) -> Result<(), Refusal> {
        remove(&self.half(id))?;
        remove(&self.whole(id))
    }

    fn whole(&self, id: &MessageId) -> PathBuf {
        self.root.join(id.to_string())
    }

    fn half(&self, id: &MessageId) -> PathBuf {
        self.half.join(id.to_string())
    }
}

/// The files of one message on their way in. What was put stays when this is dropped, for the next time.
pub struct Taking {
    root: PathBuf,
    half: PathBuf,
    files: Vec<Found>,
    /// For each file whether it is there and whole.
    there: Vec<bool>,
    /// The folder that they are put into. None when all of it is in its place already.
    at: Option<File>,
    whole: PathBuf,
}

impl Taking {
    /// What still has to be put, in the order of the offer.
    pub fn missing(&self) -> impl Iterator<Item = &Found> {
        let files = self.files.iter().zip(&self.there);
        files.filter(|(_, there)| !**there).map(|(file, _)| file)
    }

    /// Writes one file and checks it on the way. It reads one piece more than was offered at most. When it is
    /// refused, nothing of it stays.
    pub fn put(&mut self, name: &FileName, from: impl Read) -> Result<(), Refusal> {
        let refused = |fault| Refusal::new(fault, name.as_str());
        let mut names = self.files.iter().map(|file| &file.name);
        let count = names.position(|it| it == name);
        let count = count.ok_or_else(|| refused(Fault::Missing))?;
        let Some(at) = self.at.as_ref().filter(|_| !self.there[count]) else {
            return Err(refused(Fault::Taken));
        };
        write(at, &self.files[count], from).map_err(refused)?;
        self.there[count] = true;
        Ok(())
    }

    /// Puts the whole message in its place, all at once, and gives its folder.
    pub fn finish(self) -> Result<PathBuf, Refusal> {
        if let Some(file) = self.missing().next() {
            return Err(Refusal::new(Fault::Missing, file.name.as_str()));
        }
        if let Some(at) = &self.at {
            self.kept(at).map_err(|error| unwritten(&error))?;
        }
        Ok(self.whole)
    }

    /// First all that is in the folder is safe on the disk, and only then it is in its place. All at the end and not
    /// one after the other: a disk that is slow at this is so for each time, and not for how much it is.
    fn kept(&self, at: &File) -> io::Result<()> {
        let names = || self.files.iter().map(|file| file.name.as_str());
        let open = |name| openat(at, name, OFlags::CLOEXEC, Mode::empty());
        for name in names() {
            File::from(open(name)?).sync_all()?;
        }
        for folder in names().flat_map(above).collect::<BTreeSet<_>>() {
            fsync(open(folder)?)?;
        }
        fsync(at)?;
        let id = self.whole.file_name().unwrap_or_default();
        fs::rename(self.half.join(id), &self.whole)?;
        fsync(File::open(&self.root)?)?;
        Ok(fsync(File::open(&self.half)?)?)
    }
}

/// Which of these files are there and whole. None if there is anything else, or nothing at all.
fn looked_at(place: &Path, files: &[Found]) -> Option<Vec<bool>> {
    // Whatever was offered passed the limits, and anything else ends it.
    let rules = Rules {
        limits: Limits {
            files: files.len(),
            bytes: u64::MAX,
            names: usize::MAX,
        },
        entries: usize::MAX,
        // This and the home folder are for those who send.
        hidden: true,
        too_wide: Vec::new(),
        ..Rules::default()
    };
    if place.is_symlink() {
        return None;
    }
    let folder = Folder::open(place, rules).ok()?;
    let there = folder.walk(&["."]).ok()?;
    let folders: BTreeSet<_> = files
        .iter()
        .flat_map(|file| above(file.name.as_str()))
        .collect();
    if there
        .left_out
        .iter()
        .any(|empty| !folders.contains(empty.as_str()))
    {
        return None;
    }
    let mut whole = vec![false; files.len()];
    for seen in &there.files {
        let count = files.iter().position(|file| file.name == seen.name)?;
        let file = &files[count];
        whole[count] =
            seen.bytes == file.bytes && folder.hash(seen).is_ok_and(|hash| hash == file.hash);
    }
    Some(whole)
}

/// Writes a file that is not there yet, and takes it away again if it is not the one.
fn write(at: &File, file: &Found, from: impl Read) -> Result<(), Fault> {
    let failed = |error: Errno| unwritable(&error.into());
    let name = file.name.as_str();
    let mut folder = at.try_clone().map_err(|error| unwritable(&error))?;
    let mut last = name;
    for (part, so_far) in parts(name) {
        last = part;
        if so_far == name {
            break;
        }
        match mkdirat(&folder, part, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(failed(error)),
        }
        let flags = [
            OFlags::RDONLY,
            OFlags::DIRECTORY,
            OFlags::NOFOLLOW,
            OFlags::CLOEXEC,
        ];
        let flags = flags.into_iter().collect();
        folder = openat(&folder, part, flags, Mode::empty())
            .map_err(failed)?
            .into();
    }
    let flags = [
        OFlags::WRONLY,
        OFlags::CREATE,
        OFlags::EXCL,
        OFlags::CLOEXEC,
    ];
    let new = openat(
        &folder,
        last,
        flags.into_iter().collect(),
        Mode::from_raw_mode(0o600),
    );
    let new = new.map_err(|error| match error {
        Errno::EXIST => Fault::Taken,
        _ => failed(error),
    })?;
    copy(from, new.into(), file).inspect_err(|_| {
        // If even that fails, it is found when somebody goes on with this message.
        let _ = unlinkat(&folder, last, AtFlags::empty());
    })
}

fn copy(mut from: impl Read, mut to: File, file: &Found) -> Result<(), Fault> {
    let mut hasher = blake3::Hasher::new();
    let mut piece = vec![0; PIECE];
    loop {
        let read = match from.read(&mut piece) {
            Ok(0) => break,
            Ok(read) => &piece[..read],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(Fault::Unreadable(error.kind())),
        };
        hasher.update(read);
        // Before it is written: whoever sends more than they offered does not fill the disk.
        if hasher.count() > file.bytes {
            return Err(Fault::Different);
        }
        to.write_all(read).map_err(|error| unwritable(&error))?;
    }
    match hasher.count() == file.bytes && *hasher.finalize().as_bytes() == file.hash {
        true => Ok(()),
        false => Err(Fault::Different),
    }
}

/// Makes a folder that only the user may look into, and makes one so that is there.
fn make_private(folder: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    Ok(fchmod(File::open(folder)?, Mode::RWXU)?)
}

/// A link counts, wherever it leads.
fn is_there(path: &Path) -> Result<bool, Refusal> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Fault::Unreadable(error.kind()).into()),
    }
}

/// It follows no link.
fn remove(folder: &Path) -> Result<(), Refusal> {
    match fs::remove_dir_all(folder) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(unwritten(&error)),
        _ => Ok(()),
    }
}

fn unwritten(error: &io::Error) -> Refusal {
    unwritable(error).into()
}

fn unwritable(error: &io::Error) -> Fault {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Fault::NoRoom,
        kind => Fault::Unwritable(kind),
    }
}
