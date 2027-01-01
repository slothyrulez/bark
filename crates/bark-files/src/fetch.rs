use std::fs::File;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;

use bao_tree::io::DecodeError;
use bao_tree::io::outboard::PreOrderOutboard;
use bao_tree::io::sync::{decode_ranges, encode_ranges_validated};
use bao_tree::{BaoTree, ChunkNum, ChunkRanges};
use rustix::fs::{AtFlags, CWD, Mode, OFlags, openat, unlinkat};
use rustix::io::Errno;
use rustix::path::Arg;

use crate::pieces::{BLOCK, chunks, pieces};
use crate::received::{made_for, unwritable};
use crate::{Fault, Found, PIECE, Refusal, Taking, Whole, length};

/// Pieces of one file that follow each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// Its number in the offer.
    pub file: u32,
    pub first: u32,
    pub pieces: u32,
}

/// What the one that fetches does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Asks for these, and may go on to the next question before they are there.
    Ask(Run),
    /// All that can be asked for now is on its way.
    Wait,
    /// All pieces are there.
    Done,
}

/// The files of one message on their way in, in pieces. What was put stays when this is dropped, for the next time.
///
/// It dials nobody: who holds it asks for what `next` names, and puts what comes.
pub struct Fetch {
    taking: Taking,
    /// The folder for the hashes. None when all files are in their place already.
    hashes: Option<File>,
    parts: Vec<Part>,
}

impl Fetch {
    pub(crate) fn new(taking: Taking, hashes: &Path, parts: Vec<Part>) -> Result<Self, Refusal> {
        let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let open = || openat(CWD, hashes, flags, Mode::empty()).map(File::from);
        let hashes = taking.from.is_some().then(open).transpose();
        Ok(Self {
            hashes: hashes.map_err(|error| unwritable(&error.into()))?,
            taking,
            parts,
        })
    }

    /// How many bytes are not there yet.
    pub fn missing(&self) -> u64 {
        let files = self.taking.files.iter().zip(&self.taking.there);
        let missing = files.zip(&self.parts).filter(|((_, there), _)| !**there);
        missing.map(|((file, _), part)| part.missing(file)).sum()
    }

    /// The last piece of a file comes first, because only that one shows its size. Until it is there nothing more of
    /// that file is asked for.
    #[allow(clippy::should_implement_trait)] // After `Wait` there may be more, so it is no iterator.
    pub fn next(&mut self) -> Next {
        let mut next = Next::Done;
        let files = self.taking.files.iter().zip(&self.taking.there);
        for ((number, (file, there)), part) in (0..).zip(files).zip(&mut self.parts) {
            if *there {
                continue;
            }
            next = Next::Wait;
            if let Some((first, pieces)) = part.next(file) {
                part.asked |= chunks(first, pieces);
                return Next::Ask(Run {
                    file: number,
                    first,
                    pieces,
                });
            }
        }
        next
    }

    /// How long a piece is that was asked for, from what was offered alone. None if there is no such piece.
    pub fn length(&self, file: u32, number: u32) -> Option<usize> {
        let file = self.taking.files.get(usize::try_from(file).ok()?)?;
        length(file.bytes, number)
    }

    /// Checks a piece and writes it. One that does not fit is not taken, and `next` names it once more. The second
    /// time in the same file it is `Different`, and then the files of this message will never be right. After any other
    /// fault what is there stays, and it may go on later.
    pub fn put(&mut self, file: u32, number: u32, bytes: &[u8]) -> Result<(), Refusal> {
        let length = self.length(file, number).ok_or(Fault::Missing)?;
        // It has a length, so it is there.
        let count = usize::try_from(file).unwrap_or(usize::MAX);
        let (offered, part) = (&self.taking.files[count], &mut self.parts[count]);
        let refused = |fault| Refusal::new(fault, offered.name.as_str());
        let chunks = chunks(number, 1);
        if self.taking.there[count] || part.there.is_superset(&chunks) {
            return Err(refused(Fault::Taken));
        }
        let Some(hashes) = &self.hashes else {
            return Err(refused(Fault::Taken));
        };
        part.asked -= chunks.clone();
        // What is behind the end of a piece nobody else would see.
        let fits = bytes.len() == length
            && write(&self.taking.at, hashes, count, offered, &chunks, bytes).map_err(refused)?;
        if fits {
            part.there |= chunks;
            self.taking.there[count] = part.missing(offered) == 0;
            return Ok(());
        }
        match std::mem::replace(&mut part.has_failed, true) {
            true => Err(refused(Fault::Different)),
            false => Ok(()),
        }
    }

    /// The connection broke: what was asked for and has not come is asked for once more. What did not fit still counts.
    pub fn ask_again(&mut self) {
        for part in &mut self.parts {
            part.asked = ChunkRanges::empty();
        }
    }

    /// When all pieces are there: as for files that came whole. It is `Changed` if the disk no longer has what was
    /// checked. That is not for good: a new `fetch` finds what is right, and asks for the rest.
    pub fn whole(self) -> Result<Whole, Refusal> {
        self.taking.whole()
    }
}

/// What there is of a file.
#[derive(Default)]
pub(crate) struct Part {
    there: ChunkRanges,
    /// And has not come yet.
    asked: ChunkRanges,
    /// Whether a piece did not fit.
    has_failed: bool,
}

impl Part {
    /// What a stop left. Nothing is believed that its hashes do not show.
    pub(crate) fn left(
        files: &Path,
        hashes: &Path,
        count: usize,
        file: &Found,
    ) -> io::Result<Self> {
        let mut part = Self::default();
        let open = || {
            let Some(data) = open_half(CWD, files.join(file.name.as_str()))? else {
                return Ok(None);
            };
            // With more behind its end it would never be whole.
            if data.metadata()?.len() > file.bytes {
                data.set_len(file.bytes)?;
            }
            let hashes = open_half(CWD, hashes.join(count.to_string()))?;
            Ok::<_, io::Error>(hashes.map(|hashes| (data, tree(file, hashes))))
        };
        let Some((data, tree)) = open()? else {
            return Ok(part);
        };
        for number in 0..pieces(file.bytes).unwrap_or(0) {
            let chunks = chunks(number, 1);
            if encode_ranges_validated(&data, &tree, &chunks, io::sink()).is_ok() {
                part.there |= chunks;
            }
        }
        Ok(part)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.there.is_empty()
    }

    /// How many bytes of the file are not there.
    pub(crate) fn missing(&self, file: &Found) -> u64 {
        let (ranges, _) = self.there.boundaries().as_chunks();
        let there = ranges
            .iter()
            .map(|[from, until]| until.to_bytes().min(file.bytes) - from.to_bytes());
        file.bytes - there.sum::<u64>()
    }

    /// The first piece to ask for now, and how many.
    fn next(&self, file: &Found) -> Option<(u32, u32)> {
        let last = pieces(file.bytes)?.checked_sub(1)?;
        let is_there = self.there.is_superset(&chunks(last, 1));
        let wanted = if is_there {
            chunks(0, last)
        } else {
            chunks(last, 1)
        };
        let open = wanted - self.there.clone() - self.asked.clone();
        let [from, until, ..] = open.boundaries() else {
            return None;
        };
        let piece = |chunk: &ChunkNum| u32::try_from(chunk.to_bytes() / PIECE).ok();
        Some((piece(from)?, piece(until)? - piece(from)?))
    }
}

/// Whether it fits. What does is on the disk after that, also when the rest of the piece does not.
fn write(
    at: &File,
    hashes: &File,
    count: usize,
    file: &Found,
    chunks: &ChunkRanges,
    mut bytes: &[u8],
) -> Result<bool, Fault> {
    let open = || {
        let (folder, name) = made_for(at, file)?;
        let data = made_half(&folder, name)?;
        Ok::<_, io::Error>((data, made_half(hashes, &count.to_string())?))
    };
    let (data, hashes) = open().map_err(|error| unwritable(&error))?;
    match decode_ranges(&mut bytes, chunks, data, tree(file, hashes)) {
        Ok(()) => Ok(true),
        Err(DecodeError::Io(error)) => Err(unwritable(&error)),
        Err(_) => Ok(false),
    }
}

fn tree(file: &Found, hashes: File) -> PreOrderOutboard<File> {
    PreOrderOutboard {
        root: file.hash.into(),
        tree: BaoTree::new(file.bytes, BLOCK),
        data: hashes,
    }
}

/// Opens a file that is there from before. One that has another name too is not ours alone, so it is none, and neither
/// is a link, nor what nobody may open. Any other fault may be over soon, and the file is still good then.
fn open_half(folder: impl AsFd, name: impl Arg) -> io::Result<Option<File>> {
    let flags = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let open = match openat(folder, name, flags, Mode::empty()) {
        Ok(open) => File::from(open),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP | Errno::NXIO | Errno::ACCESS) => {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let is = open.metadata()?;
    Ok((is.is_file() && is.nlink() == 1).then_some(open))
}

/// The same, and makes it if there is none. What else is there goes.
fn made_half(folder: &File, name: &str) -> io::Result<File> {
    if let Some(open) = open_half(folder, name)? {
        return Ok(open);
    }
    match unlinkat(folder, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => {}
        Err(error) => return Err(error.into()),
    }
    let flags = OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    Ok(openat(folder, name, flags, Mode::from_raw_mode(0o600))?.into())
}
