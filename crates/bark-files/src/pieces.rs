use std::fs::File;
use std::io::{self, BufReader};

use bao_tree::io::EncodeError;
use bao_tree::io::outboard::PreOrderOutboard;
use bao_tree::io::sync::{CreateOutboard as _, encode_ranges_validated, truncate_ranges};
use bao_tree::iter::ResponseIterRef;
use bao_tree::{BaoTree, BlockSize, ChunkNum, ChunkRanges};

use crate::{Fault, Folder, Found, Refusal, Seen};

/// How much of a file is in one piece, without its hashes. The last piece of a file may have less.
pub const PIECE: u64 = 1024 * 1024;

/// No piece is longer, whatever size its file has.
pub const PIECE_MAX: usize = 1024 * 1024 + 12 * 1024;

/// What is checked at once: 16 KiB.
pub(crate) const BLOCK: BlockSize = BlockSize::from_chunk_log(4);

/// How long a piece of a file of this size is, with its hashes. None if the file has no such piece: an empty one has
/// none at all, and neither has one that is larger than `u32::MAX` pieces.
///
/// It is not sent with the piece, so what does not have this length does not fit.
pub fn length(bytes: u64, number: u32) -> Option<usize> {
    if number >= pieces(bytes)? {
        return None;
    }
    let ranges = chunks(number, 1);
    let parts = ResponseIterRef::new(BaoTree::new(bytes, BLOCK), truncate_ranges(&ranges, bytes));
    Some(parts.map(|part| part.size()).sum())
}

/// How many pieces a file of this size has. None if they are too many.
pub(crate) fn pieces(bytes: u64) -> Option<u32> {
    u32::try_from(bytes.div_ceil(PIECE)).ok()
}

/// Pieces that follow each other, in the unit of the hashes.
pub(crate) fn chunks(first: u32, pieces: u32) -> ChunkRanges {
    let chunk = |piece: u64| ChunkNum(piece * (PIECE / 1024));
    let first = u64::from(first);
    ChunkRanges::from(chunk(first)..chunk(first + u64::from(pieces)))
}

/// The files of a message, for the machine that fetches them.
pub struct Given {
    folder: Folder,
    files: Vec<Found>,
    known: Known,
    /// The last one that was asked for. Only one, however many files there are.
    open: Option<(usize, File)>,
}

/// What was learned of the files of a message by reading them. Nothing is open for it.
#[derive(Default)]
pub struct Known {
    /// Of each file that was asked for: 64 bytes for each 16 KiB of it.
    hashes: Vec<Option<PreOrderOutboard<Vec<u8>>>>,
    /// Why a file is not given any more.
    refused: Vec<Option<Refusal>>,
}

impl Given {
    /// The files as they were offered, in that order. The folder is that of the session, with its rules.
    pub fn new(folder: Folder, files: Vec<Found>) -> Self {
        Self::again(folder, files, Known::default())
    }

    /// The same files as before, with what is known of them. What is read is still compared with it.
    pub fn again(folder: Folder, files: Vec<Found>, mut known: Known) -> Self {
        known.hashes.resize_with(files.len(), || None);
        known.refused.resize(files.len(), None);
        Self {
            folder,
            files,
            known,
            open: None,
        }
    }

    /// Closes the folder and the files.
    pub fn close(self) -> Known {
        self.known
    }

    /// A piece with the hashes that show that it belongs to its file. The first one of a file takes as long as to read
    /// all of it. Nothing is given that is not as it was offered. A file that was refused once stays refused: else all of
    /// it would be read each time, as often as the other machine asks. But not after a fault that says nothing of it.
    pub fn piece(&mut self, file: u32, number: u32) -> Result<Vec<u8>, Refusal> {
        let count = usize::try_from(file).unwrap_or(usize::MAX);
        let offered = self.files.get(count).ok_or(Fault::Missing)?;
        let refused = |fault| Refusal::new(fault, offered.name.as_str());
        let length = length(offered.bytes, number).ok_or_else(|| refused(Fault::Missing))?;
        if let Some(refusal) = &self.known.refused[count] {
            return Err(refusal.clone());
        }
        let piece = self.read(count, number, length);
        if let Err(refusal) = &piece
            && !refusal.fault().is_passing()
        {
            self.known.refused[count] = Some(refusal.clone());
        }
        piece
    }

    fn read(&mut self, count: usize, number: u32, length: usize) -> Result<Vec<u8>, Refusal> {
        let offered = &self.files[count];
        let refused = |fault| Refusal::new(fault, offered.name.as_str());
        let open = match self.open.take() {
            Some((last, open)) if last == count => open,
            _ => {
                let seen = Seen {
                    name: offered.name.clone(),
                    bytes: offered.bytes,
                };
                self.folder.read(&seen)?
            }
        };
        let hashes = match self.known.hashes[count].take() {
            Some(hashes) => hashes,
            None => hashes_of(&open, offered).map_err(refused)?,
        };
        let mut piece = Vec::with_capacity(length);
        let made = encode_ranges_validated(&open, &hashes, &chunks(number, 1), &mut piece);
        self.known.hashes[count] = Some(hashes);
        made.map_err(|error| refused(unencoded(error)))?;
        self.open = Some((count, open));
        Ok(piece)
    }
}

fn hashes_of(open: &File, offered: &Found) -> Result<PreOrderOutboard<Vec<u8>>, Fault> {
    let is = open.metadata().map_err(|error| unread(&error))?;
    if is.len() != offered.bytes {
        return Err(Fault::Changed);
    }
    let read = BufReader::with_capacity(131_072, open);
    let hashes = PreOrderOutboard::<Vec<u8>>::create_sized(read, offered.bytes, BLOCK);
    let hashes = hashes.map_err(|error| unread(&error))?;
    match *hashes.root.as_bytes() == offered.hash {
        true => Ok(hashes),
        false => Err(Fault::Changed),
    }
}

fn unencoded(error: EncodeError) -> Fault {
    match error {
        EncodeError::Io(error) => unread(&error),
        _ => Fault::Changed,
    }
}

/// One that ends too soon has become shorter.
fn unread(error: &io::Error) -> Fault {
    match error.kind() {
        io::ErrorKind::UnexpectedEof => Fault::Changed,
        kind => Fault::Unreadable(kind),
    }
}
