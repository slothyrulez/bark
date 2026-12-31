use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bark_proto::{MachineKey, MessageId};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, fchmod, fstatvfs, fsync, mkdirat, openat, unlinkat};
use rustix::io::Errno;

use crate::fetch::{Fetch, Part};
use crate::folder::{above, parts};
use crate::pieces::pieces;
use crate::refusal::is_passing;
use crate::{Fault, FileName, Folder, Found, Limits, PIECE, Refusal, Rules, check};

/// How much is read and written at once, whatever size a file has.
const READ: usize = 131_072;

/// The files of a message that are not in their place yet, in its folder of `half`.
const FILES: &str = "files";
/// Beside them, for files that come in pieces: the hashes of each, by its number in the offer.
const HASHES: &str = "hashes";
/// Beside them, when the message is over: seconds since 1970. Here it is not in the way of any name that is offered.
const UNTIL: &str = "until";

/// The folder for all files that arrive. Each message has a folder of its own in it, by its id, and that is
/// there only when all of its files are whole. Until then they lie in another folder, `half`: whoever may read
/// what has arrived may not see them before. There each has a folder below that of the machine it comes from, because
/// two machines can choose the same id.
///
/// One node uses it at a time.
pub struct Received {
    root: PathBuf,
    half: PathBuf,
    held: Held,
}

/// Where the files of a message lie, below the folder for all that arrive.
pub fn place_of(root: &Path, id: &MessageId) -> PathBuf {
    root.join(id.to_string())
}

/// The messages that somebody works with. Nobody else may touch their files meanwhile.
type Held = Arc<Mutex<HashSet<(Option<MachineKey>, MessageId)>>>;

/// A message that was begun, and is not settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Half {
    pub from: MachineKey,
    pub id: MessageId,
    /// When the message is over. None if that cannot be read.
    pub until: Option<SystemTime>,
    /// When somebody last began to take it, or went on.
    pub begun: SystemTime,
}

impl Received {
    /// Makes both folders if they are not there. Only the user may look into them. They have to be on one disk.
    pub fn open(root: &Path, half: &Path) -> Result<Self, Refusal> {
        let made = |folder: &Path| {
            let made = make_private(folder).and_then(|()| folder.canonicalize());
            let made = made.and_then(|real| Ok((real.metadata()?.dev(), real)));
            made.map_err(|error| unwritten(&error))
        };
        let ((disk, root), (other, half)) = (made(root)?, made(half)?);
        match disk == other {
            true => Ok(Self {
                root,
                half,
                held: Held::default(),
            }),
            false => Err(Fault::TwoDisks.into()),
        }
    }

    /// Begins to take the files of a message, or goes on after a stop. What lies there is read and checked again.
    /// Nothing is made for an offer that is refused. `leave_free` is how many bytes the disk keeps, and `until` is
    /// when the message is over: `halves` tells it, and nothing is deleted here because of it.
    ///
    /// Files that are in their place already are only looked at. If they are not as they were offered, somebody
    /// worked with them: that is a refusal, and they stay.
    pub fn begin(
        &self,
        from: &MachineKey,
        id: &MessageId,
        files: Vec<Found>,
        limits: &Limits,
        leave_free: u64,
        until: SystemTime,
    ) -> Result<Taking, Refusal> {
        let taking = self.start(from, id, files, limits, leave_free, until, false);
        taking.map(|(taking, _)| taking)
    }

    /// As `begin`, for files that come in pieces from another machine. Of a file that is not whole, each piece is
    /// checked again, and those that are right stay.
    pub fn fetch(
        &self,
        from: &MachineKey,
        id: &MessageId,
        files: Vec<Found>,
        limits: &Limits,
        leave_free: u64,
        until: SystemTime,
    ) -> Result<Fetch, Refusal> {
        // An empty file has no piece that could show it.
        let nothing = blake3::hash(&[]);
        let mut empty = files.iter().filter(|file| file.bytes == 0);
        if let Some(file) = empty.find(|file| file.hash != *nothing.as_bytes()) {
            return Err(Refusal::new(Fault::Different, file.name.as_str()));
        }
        if let Some(file) = files.iter().find(|file| pieces(file.bytes).is_none()) {
            let most = u64::from(u32::MAX) * PIECE;
            let fault = Fault::TooLarge { most };
            return Err(Refusal::new(fault, file.name.as_str()));
        }
        let (mut taking, parts) = self.start(from, id, files, limits, leave_free, until, true)?;
        let empty = taking.missing().filter(|file| file.bytes == 0);
        for name in empty.map(|file| file.name.clone()).collect::<Vec<_>>() {
            taking.put(&name, io::empty())?;
        }
        let hashes = self.half(from, id).join(HASHES);
        Fetch::new(taking, &hashes, parts)
    }

    /// The parts are those of files that are not whole, and all empty if it is not `in_pieces`.
    #[allow(clippy::too_many_arguments)]
    fn start(
        &self,
        from: &MachineKey,
        id: &MessageId,
        files: Vec<Found>,
        limits: &Limits,
        leave_free: u64,
        until: SystemTime,
        in_pieces: bool,
    ) -> Result<(Taking, Vec<Part>), Refusal> {
        let offered = files.iter().map(|file| (file.name.as_str(), file.bytes));
        check(offered, limits)?;
        let hold = self.hold(Some(from), id)?;
        let (place, half) = (self.place(id), self.half(from, id));
        if is_there(&place)? {
            if !self.is_from(from, id)? {
                return Err(Fault::Taken.into());
            }
            return match looked_at(&place, &files)? {
                Some(there) if there.iter().all(|there| *there) => {
                    let parts = files.iter().map(|_| Part::default()).collect();
                    let taking = Taking {
                        at: File::open(&place).map_err(|error| unreadable(&error))?,
                        from: None,
                        files,
                        there,
                        place,
                        hold,
                    };
                    Ok((taking, parts))
                }
                _ => Err(Fault::Taken.into()),
            };
        }
        if !is_folder(&half) {
            remove(&half)?;
        }
        // Whatever else is with the files would arrive too, so then it begins anew.
        let mut there = match looked_at(&half.join(FILES), &files)? {
            Some(there) => there,
            None => {
                remove(&half.join(FILES))?;
                vec![false; files.len()]
            }
        };
        let hashes = half.join(HASHES);
        if !is_folder(&hashes) {
            remove(&hashes)?;
        }
        let mut parts: Vec<Part> = files.iter().map(|_| Part::default()).collect();
        if in_pieces {
            for (count, file) in files.iter().enumerate() {
                if there[count] {
                    continue;
                }
                let left = Part::left(&half.join(FILES), &hashes, count, file);
                let refused = |error| Refusal::new(unwritable(&error), file.name.as_str());
                parts[count] = left.map_err(refused)?;
                there[count] = file.bytes > 0 && parts[count].missing(file) == 0;
            }
        }
        let missing = || {
            let files = files.iter().zip(&there).zip(&parts);
            files.filter(|((_, there), _)| !**there)
        };
        let need: u64 = missing().map(|((file, _), part)| part.missing(file)).sum();
        // Also when they are empty: each needs a name, and its folders.
        if missing().next().is_some() {
            self.has_room(need, leave_free)?;
        }
        let made = make_private(&self.half.join(from.to_string()))
            .and_then(|()| make_private(&half))
            .and_then(|()| make_private(&half.join(FILES)))
            .and_then(|()| match in_pieces {
                true => make_private(&hashes),
                false => Ok(()),
            })
            .and_then(|()| File::open(half.join(FILES)))
            .and_then(|at| write_note(&half, until, Made::of(&at.metadata()?)).map(|()| at));
        let at = made.map_err(|error| unwritten(&error))?;
        for ((file, _), _) in missing().filter(|(_, part)| part.is_empty()) {
            // One that is not whole, if it is there.
            let name = file.name.as_str();
            match unlinkat(&at, name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => {}
                Err(error) => return Err(Refusal::new(unwritable(&error.into()), name)),
            }
        }
        let taking = Taking {
            at,
            from: Some(half.join(FILES)),
            files,
            there,
            place,
            hold,
        };
        Ok((taking, parts))
    }

    /// Whether the disk has room for as many bytes now, and keeps these free besides.
    pub fn has_room(&self, bytes: u64, leave_free: u64) -> Result<(), Refusal> {
        let disk = File::open(&self.root).and_then(|root| Ok(fstatvfs(root)?));
        let disk = disk.map_err(|error| unwritten(&error))?;
        match bytes.saturating_add(leave_free) > disk.f_bavail.saturating_mul(disk.f_frsize) {
            true => Err(Fault::NoRoom.into()),
            false => Ok(()),
        }
    }

    /// How many bytes there are of a machine: what is half, and these messages where they are in their place. Not those
    /// of the message `but`, which somebody is about to take.
    pub fn bytes_of(
        &self,
        from: &MachineKey,
        messages: &[MessageId],
        but: &MessageId,
    ) -> Result<u64, Refusal> {
        let halves = called::<MessageId>(&self.half.join(from.to_string()));
        let halves = match halves {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
            halves => halves.map_err(|error| unreadable(&error))?,
        };
        let halves = halves.iter().filter(|id| *id != but);
        // Those that are in their place and not settled have no files here.
        let halves = halves.map(|id| self.half(from, id).join(FILES));
        let placed = messages.iter().filter(|id| *id != but);
        let mut bytes = 0_u64;
        for folder in halves.chain(placed.map(|id| self.place(id))) {
            let of_it = bytes_in(&folder).map_err(|error| unreadable(&error))?;
            bytes = bytes.saturating_add(of_it);
        }
        Ok(bytes)
    }

    /// Whether the files of a message are in their place.
    pub fn has(&self, id: &MessageId) -> Result<bool, Refusal> {
        is_there(&self.place(id))
    }

    /// The messages whose files are in their place.
    pub fn arrived(&self) -> Result<Vec<MessageId>, Refusal> {
        called(&self.root).map_err(|error| unreadable(&error))
    }

    /// The messages that were begun and are not settled.
    pub fn halves(&self) -> Result<Vec<Half>, Refusal> {
        let half = |from, id| {
            let folder = self.half(&from, &id);
            let begun = match folder.symlink_metadata().and_then(|it| it.modified()) {
                Ok(begun) => begun,
                // It was settled since its name was read.
                Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
                Err(error) => return Some(Err(error)),
            };
            // One that cannot be read now does not hold up all others.
            let note = read_note(&folder).ok().flatten();
            Some(Ok(Half {
                from,
                id,
                until: note.map(|(until, _)| until),
                begun,
            }))
        };
        let halves = || {
            let mut halves = Vec::new();
            for from in called::<MachineKey>(&self.half)? {
                let folder = self.half.join(from.to_string());
                if !is_folder(&folder) {
                    continue;
                }
                let ids = called(&folder)?;
                halves.extend(ids.into_iter().filter_map(|id| half(from, id)));
            }
            halves.into_iter().collect::<io::Result<Vec<Half>>>()
        };
        halves().map_err(|error| unreadable(&error))
    }

    /// Takes the files of a message out of their place again, for one that could not be kept. They are not lost: who
    /// begins with it once more finds them. It is no fault if there are none, and those of another machine stay.
    pub fn back(&self, from: &MachineKey, id: &MessageId) -> Result<(), Refusal> {
        let _hold = self.hold(Some(from), id)?;
        let (place, half) = (self.place(id), self.half(from, id));
        if !is_there(&place)? || !self.is_from(from, id)? {
            return Ok(());
        }
        fs::rename(place, half.join(FILES)).map_err(|error| unwritten(&error))
    }

    /// The message is kept, and its files do not have to go back any more. It waits for the disk: from here on they are
    /// in their place also after a loss of power.
    pub fn settled(&self, from: &MachineKey, id: &MessageId) -> Result<(), Refusal> {
        let _hold = self.hold(Some(from), id)?;
        let kept = File::open(&self.root).and_then(|root| Ok(fsync(root)?));
        kept.map_err(|error| unwritten(&error))?;
        remove(&self.half(from, id))
    }

    /// Deletes what is half of a message, or what waits to be put in its place. It is no fault if there is nothing.
    pub fn forget(&self, from: &MachineKey, id: &MessageId) -> Result<(), Refusal> {
        let _hold = self.hold(Some(from), id)?;
        remove(&self.half(from, id))
    }

    /// Deletes the files of a message that are in their place. It is no fault if there are none.
    pub fn remove(&self, id: &MessageId) -> Result<(), Refusal> {
        let _hold = self.hold(None, id)?;
        remove(&self.place(id))
    }

    /// Without a machine it is the message of every one.
    fn hold(&self, from: Option<&MachineKey>, id: &MessageId) -> Result<Hold, Refusal> {
        if let Some(from) = from {
            // Where the messages of a machine lie nothing else is of use, and a link would lead elsewhere.
            let folder = self.half.join(from.to_string());
            // Never a folder: another message may just have made it.
            if folder.symlink_metadata().is_ok_and(|it| !it.is_dir()) {
                match fs::remove_file(&folder) {
                    Err(error) if !is_folder(&folder) && is_there(&folder)? => {
                        return Err(unwritten(&error));
                    }
                    _ => {}
                }
            }
        }
        let it = (from.copied(), *id);
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let meets = |(by, held): &(Option<MachineKey>, MessageId)| {
            held == id && (by.is_none() || from.is_none() || *by == it.0)
        };
        if held.iter().any(meets) {
            return Err(Fault::Busy.into());
        }
        held.insert(it);
        Ok(Hold {
            held: self.held.clone(),
            it,
        })
    }

    /// Whether what is in its place came from this machine and is not settled. Then it is the folder that was made for
    /// its files.
    fn is_from(&self, from: &MachineKey, id: &MessageId) -> Result<bool, Refusal> {
        let place = self.place(id).symlink_metadata();
        let place = place.map_err(|error| unreadable(&error))?;
        let noted = read_note(&self.half(from, id));
        let noted = noted.map_err(|error| unreadable(&error))?;
        Ok(noted.is_some_and(|(_, made)| made == Made::of(&place)))
    }

    fn place(&self, id: &MessageId) -> PathBuf {
        place_of(&self.root, id)
    }

    fn half(&self, from: &MachineKey, id: &MessageId) -> PathBuf {
        self.half.join(from.to_string()).join(id.to_string())
    }
}

struct Hold {
    held: Held,
    it: (Option<MachineKey>, MessageId),
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.remove(&self.it);
    }
}

/// The files of one message on their way in. What was put stays when this is dropped, for the next time.
pub struct Taking {
    /// The folder that they are put into.
    pub(crate) at: File,
    /// Its path. None when all of it is in its place already.
    pub(crate) from: Option<PathBuf>,
    pub(crate) files: Vec<Found>,
    /// For each file whether it is there and whole.
    pub(crate) there: Vec<bool>,
    place: PathBuf,
    hold: Hold,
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
        if self.there[count] {
            return Err(refused(Fault::Taken));
        }
        write(&self.at, &self.files[count], from).map_err(refused)?;
        self.there[count] = true;
        Ok(())
    }

    /// When all files are there: reads and checks them once more, and makes them safe on the disk. This is the slow
    /// part, and they are not in their place after it.
    pub fn whole(self) -> Result<Whole, Refusal> {
        if let Some(file) = self.missing().next() {
            return Err(Refusal::new(Fault::Missing, file.name.as_str()));
        }
        // Hours may have gone by, and the first files were checked at the beginning.
        let lies = self.from.as_ref().unwrap_or(&self.place);
        let there = looked_at(lies, &self.files)?.ok_or(Fault::Changed)?;
        if let Some((file, _)) = self.files.iter().zip(there).find(|(_, there)| !there) {
            return Err(Refusal::new(Fault::Changed, file.name.as_str()));
        }
        self.keep(lies).map_err(|error| unwritten(&error))?;
        Ok(Whole {
            from: self.from,
            place: self.place,
            _hold: self.hold,
        })
    }

    /// All at the end and not one after the other: a disk that is slow at this is so for each time, and not for how
    /// much it is.
    fn keep(&self, lies: &Path) -> io::Result<()> {
        let names = || self.files.iter().map(|file| file.name.as_str());
        // Whatever is there by now, it holds up nobody.
        let open = |name, only| {
            let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | only;
            openat(&self.at, name, flags, Mode::empty())
        };
        for name in names() {
            File::from(open(name, OFlags::empty())?).sync_all()?;
        }
        for folder in names().flat_map(above).collect::<BTreeSet<_>>() {
            fsync(open(folder, OFlags::DIRECTORY)?)?;
        }
        fsync(&self.at)?;
        // `half/<machine>/<message>` and the two above it, or `files` when they are in their place.
        let above = if self.from.is_some() { 3 } else { 1 };
        for folder in lies.ancestors().skip(1).take(above) {
            fsync(File::open(folder)?)?;
        }
        Ok(())
    }
}

/// All files of a message, checked and safe on the disk. They have to be put in their place soon: nobody looks at them
/// again before.
#[must_use]
pub struct Whole {
    /// None when they are in their place already.
    from: Option<PathBuf>,
    place: PathBuf,
    _hold: Hold,
}

impl Whole {
    /// Puts them there, all at once, and gives their folder. It is quick, and does not wait for the disk: after a loss
    /// of power they may be back in `half`, and then somebody has to begin with the message once more.
    pub fn place(self) -> Result<PathBuf, Refusal> {
        if let Some(from) = self.from {
            // An empty folder would be replaced.
            if is_there(&self.place)? {
                return Err(Fault::Taken.into());
            }
            fs::rename(from, &self.place).map_err(|error| unwritten(&error))?;
        }
        Ok(self.place)
    }
}

/// What is called like a message in a folder, or like a machine. Anything else is not ours.
fn called<T: FromStr>(folder: &Path) -> io::Result<Vec<T>> {
    let mut all = Vec::new();
    for entry in fs::read_dir(folder)? {
        let name = entry?.file_name();
        all.extend(name.to_str().and_then(|name| name.parse::<T>().ok()));
    }
    Ok(all)
}

/// Which folder was made for the files of a message. It is the same one after it was put in its place.
#[derive(PartialEq, Eq)]
struct Made {
    number: u64,
    /// In nanoseconds since 1970: a new folder may get the number of one that was deleted. 0 where nobody knows.
    born: u128,
}

impl Made {
    fn of(folder: &Metadata) -> Self {
        let born = folder.created().ok();
        let born = born.and_then(|it| it.duration_since(UNIX_EPOCH).ok());
        Self {
            number: folder.ino(),
            born: born.unwrap_or_default().as_nanos(),
        }
    }
}

/// When the message is over, and where its files are. Beside first: what is there is right until the new one is.
fn write_note(half: &Path, until: SystemTime, files: Made) -> io::Result<()> {
    let seconds = until
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let new = half.join("until.new");
    // It may be a link or a pipe, so nothing is written to what is there.
    delete(&new)?;
    let mut file = File::create_new(&new)?;
    let Made { number, born } = files;
    file.write_all(format!("{seconds} {number} {born}").as_bytes())?;
    // After a loss of power an empty one would say that the files are somebody else's, for good.
    file.sync_all()?;
    fs::rename(new, half.join(UNTIL))
}

/// None if there is none that can be read. A fault that says nothing of it is one.
fn read_note(half: &Path) -> io::Result<Option<(SystemTime, Made)>> {
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let mut text = String::new();
    let read = openat(CWD, half.join(UNTIL), flags, Mode::empty())
        .map_err(io::Error::from)
        .and_then(|file| File::from(file).take(128).read_to_string(&mut text));
    match read {
        Ok(_) => Ok(note(&text)),
        Err(error) if is_passing(&error) => Err(error),
        Err(_) => Ok(None),
    }
}

fn note(text: &str) -> Option<(SystemTime, Made)> {
    let mut words = text.split(' ');
    let seconds = words.next()?.parse().ok()?;
    let files = Made {
        number: words.next()?.parse().ok()?,
        born: words.next()?.parse().ok()?,
    };
    Some((UNIX_EPOCH.checked_add(Duration::from_secs(seconds))?, files))
}

/// Which of these files are there and whole. None if there is anything else, or nothing at all, or what nobody may
/// read. It is an error if that cannot be told now.
fn looked_at(place: &Path, files: &[Found]) -> Result<Option<Vec<bool>>, Refusal> {
    // Whatever was offered passed the limits, and anything else ends it.
    let rules = Rules {
        limits: Limits {
            files: files.len(),
            bytes: u64::MAX,
            names: usize::MAX,
            folders: usize::MAX,
        },
        entries: usize::MAX,
        // This and all below are for those who send.
        hidden: true,
        own: Vec::new(),
        too_wide: Vec::new(),
    };
    if place.is_symlink() {
        return Ok(None);
    }
    let known = |refusal: Refusal| match refusal.fault().is_passing() {
        true => Err(refusal),
        false => Ok(None),
    };
    let folder = match Folder::open(place, rules) {
        Ok(folder) => folder,
        Err(refusal) => return known(refusal),
    };
    let there = match folder.walk(&["."]) {
        Ok(there) => there,
        Err(refusal) => return known(refusal),
    };
    let folders: BTreeSet<_> = files
        .iter()
        .flat_map(|file| above(file.name.as_str()))
        .collect();
    if there
        .left_out
        .iter()
        .any(|empty| !folders.contains(empty.as_str()))
    {
        return Ok(None);
    }
    let mut whole = vec![false; files.len()];
    for seen in &there.files {
        let Some(count) = files.iter().position(|file| file.name == seen.name) else {
            return Ok(None);
        };
        let file = &files[count];
        whole[count] = seen.bytes == file.bytes
            && match folder.hash(seen) {
                Ok(hash) => hash == file.hash,
                Err(refusal) if refusal.fault().is_passing() => return Err(refusal),
                Err(_) => false,
            };
    }
    Ok(Some(whole))
}

/// Writes a file that is not there yet, and takes it away again if it is not the one.
fn write(at: &File, file: &Found, from: impl Read) -> Result<(), Fault> {
    let failed = |error: Errno| unwritable(&error.into());
    let (folder, last) = made_for(at, file).map_err(failed)?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    let new = openat(&folder, last, flags, Mode::from_raw_mode(0o600));
    let new = new.map_err(|error| match error {
        Errno::EXIST => Fault::Taken,
        _ => failed(error),
    })?;
    copy(from, new.into(), file).inspect_err(|_| {
        // If even that fails, it is found when somebody goes on with this message.
        let _ = unlinkat(&folder, last, AtFlags::empty());
    })
}

/// Makes the folders of a file, and gives the last one with the name of the file in it.
pub(crate) fn made_for<'a>(at: &File, file: &'a Found) -> Result<(File, &'a str), Errno> {
    let name = file.name.as_str();
    let open = |folder: &File, part| {
        let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        openat(folder, part, flags, Mode::empty()).map(File::from)
    };
    let mut folder = open(at, ".")?;
    let (folders, last) = name.rsplit_once('/').unwrap_or(("", name));
    for (part, _) in parts(folders) {
        match mkdirat(&folder, part, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => {}
            Err(error) => return Err(error),
        }
        folder = open(&folder, part)?;
    }
    Ok((folder, last))
}

fn copy(mut from: impl Read, mut to: File, file: &Found) -> Result<(), Fault> {
    let mut hasher = blake3::Hasher::new();
    let mut piece = vec![0; READ];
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
        Err(error) => Err(unreadable(&error)),
    }
}

fn remove(path: &Path) -> Result<(), Refusal> {
    delete(path).map_err(|error| unwritten(&error))
}

/// Of all files in a folder, at any depth. It follows no link. What goes meanwhile does not count.
fn bytes_in(folder: &Path) -> io::Result<u64> {
    let mut bytes = 0_u64;
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let entries = match fs::read_dir(&folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            match entry.metadata() {
                Ok(it) if it.is_dir() => folders.push(entry.path()),
                Ok(it) => bytes = bytes.saturating_add(it.len()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
    }
    Ok(bytes)
}

/// It follows no link, and `Path::is_dir` would.
fn is_folder(path: &Path) -> bool {
    path.symlink_metadata().is_ok_and(|it| it.is_dir())
}

/// Whatever it is. It follows no link, and it is no fault if there is nothing.
fn delete(path: &Path) -> io::Result<()> {
    let deleted = match path.symlink_metadata() {
        Ok(it) if it.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match deleted {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

fn unreadable(error: &io::Error) -> Refusal {
    Fault::Unreadable(error.kind()).into()
}

fn unwritten(error: &io::Error) -> Refusal {
    unwritable(error).into()
}

pub(crate) fn unwritable(error: &io::Error) -> Fault {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Fault::NoRoom,
        kind => Fault::Unwritable(kind),
    }
}
