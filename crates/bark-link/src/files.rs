use std::time::{Duration, Instant};

use bark_proto::MessageId;
use iroh::endpoint::{self, ConnectionError, RecvStream, SendStream};
use tokio::time::{timeout, timeout_at};

use crate::connection::{BROKEN, DONE, PIECE, close, why};
use crate::keeper::Turn;
use crate::{Delays, LinkError, LinkKey, Patience};

/// What the connection for files speaks. It is one of its own beside the link, so messages and files do not
/// share a stream. They still share the line, and on a slow one a message can be late for that.
///
/// Who dials fetches the files of one message. It opens one stream, with the id of the message, and the
/// other side answers with `WELCOME`. Then come its questions, and an answer for each piece in their
/// order. No length is on the wire: who asks knows it, so nobody can lie about it.
pub(crate) const FILES: &[u8] = b"bark-files/1";

/// The most bytes that a piece may have: 1 MiB of a file, and the hashes that prove it.
pub const PIECE_MAX: usize = 1024 * 1024 + 12 * 1024;

/// How long the other machine may need for each `PIECE` that is sent to it. It gives room back in steps of an
/// eighth of `FILES_ROOM`, which is more than one of them.
const STUCK: Duration = Duration::from_secs(60);

/// How long a no may take in all. Nobody else has a clock for it. As long as a piece may take, because one
/// may be on its way before it.
const LONGEST_NO: Duration = Duration::from_secs(600);

/// What may be on its way to the machine that fetches, and what the one that gives holds until it has
/// arrived. The more, the faster over a long way. It is a part of `FILES`: the other machine knows from the
/// room that comes back that this one still reads, and with more of it that comes too seldom. So a change
/// needs a new name.
pub(crate) const FILES_ROOM: u32 = 1024 * 1024;

const WELCOME: u8 = b'!';
const IS_PIECE: u8 = b'p';
const NOT_YET: u8 = b'w';
const NO: u8 = b'n';

const ID: usize = 16;
const QUESTION: usize = 12;
const READ_MAX: usize = 65_536;

/// A question: for some pieces of a file, one after the other. What the numbers mean is for others to
/// say, and nobody has checked those of another machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub file: u32,
    pub first: u32,
    pub pieces: u32,
}

/// Why there are no more pieces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum No {
    /// Also if there is no such message, so that nobody finds out which there are.
    NotForYou,
    /// A file is not what it was when the message was sent.
    Changed,
    /// The message has ended.
    Over,
}

impl No {
    const ALL: [(u8, Self); 3] = [
        (b'f', Self::NotForYou),
        (b'c', Self::Changed),
        (b'o', Self::Over),
    ];
}

/// This machine fetches the files of a message. The connection ends when this is dropped.
#[derive(Debug)]
pub struct Fetching {
    streams: Streams,
    turn: Turn,
    delays: Delays,
}

/// Another machine fetches the files of a message. The connection ends when this is dropped.
#[derive(Debug)]
pub struct Giving {
    streams: Streams,
    turn: Turn,
    message: MessageId,
}

impl Fetching {
    pub(crate) fn new(streams: Streams, turn: Turn) -> Self {
        Self {
            streams,
            turn,
            delays: Delays::new(Instant::now()),
        }
    }

    /// Several questions may be on their way. They are answered in their order.
    pub async fn ask(&mut self, run: Run) -> Result<(), LinkError> {
        let mut question = [0; QUESTION];
        for (at, number) in [run.file, run.first, run.pieces].into_iter().enumerate() {
            question[4 * at..][..4].copy_from_slice(&number.to_be_bytes());
        }
        self.streams.say(&[&question]).await
    }

    /// The next piece that was asked for, which has to have `length` bytes. No more are read, and
    /// nothing is made for those that have not come. After an error or a [`No`] the connection is closed,
    /// also when this is dropped before it ends.
    pub async fn piece(&mut self, length: usize) -> Result<Result<Vec<u8>, No>, LinkError> {
        if length > PIECE_MAX {
            close(&self.streams.inner, BROKEN);
            return Err(LinkError::TooLarge);
        }
        let mut delay = self.delays.wait();
        let heard = self
            .streams
            .hear(async |hears| {
                loop {
                    match hears.byte().await? {
                        IS_PIECE => return Ok(Ok(hears.exactly(length).await?)),
                        NOT_YET => delay.asks(Instant::now())?,
                        NO => {
                            let why = hears.byte().await?;
                            let no = No::ALL.into_iter().find(|(byte, _)| *byte == why);
                            return no.map(|(_, no)| Err(no)).ok_or(LinkError::OtherProtocol);
                        }
                        _ => return Err(LinkError::OtherProtocol),
                    }
                }
            })
            .await;
        if let Ok(Err(_)) = heard {
            // There is nothing more to fetch, and nothing broke. What came behind it is nothing.
            self.streams.is_cut = true;
            self.end();
        }
        heard
    }

    /// All is there. Dropping it instead says that the transfer broke.
    pub fn done(self) {
        self.end();
    }

    fn end(&self) {
        self.turn.done();
        close(&self.streams.inner, DONE);
    }
}

impl Giving {
    /// Waits until the other side has said for which message.
    pub(crate) async fn begin(inner: endpoint::Connection, turn: Turn) -> Result<Self, LinkError> {
        inner.set_max_concurrent_bi_streams(1_u32.into());
        let streams = inner.accept_bi().await;
        let (says, hears) = streams.map_err(|_| why(&inner))?;
        let mut streams = Streams::new(inner, says, hears);
        let id = streams.hear(async |hears| hears.exactly(ID).await).await?;
        let id = <[u8; ID]>::try_from(id).ok().map(MessageId::from_bytes);
        let Some(Ok(message)) = id else {
            return Err(LinkError::OtherProtocol);
        };
        streams.say(&[&[WELCOME]]).await?;
        Ok(Self {
            streams,
            turn,
            message,
        })
    }

    /// The link has proved that it is this one. Whether it may have the message is another question.
    pub fn peer(&self) -> LinkKey {
        self.turn.peer()
    }

    pub fn message(&self) -> MessageId {
        self.message
    }

    pub(crate) fn number(&self) -> u64 {
        self.turn.number()
    }

    /// The next question. `None` once the other machine has all that it wants. After an error the
    /// connection is closed, also when this is dropped before it ends.
    pub async fn asked(&mut self) -> Result<Option<Run>, LinkError> {
        let asked = self
            .streams
            .hear(async |hears| hears.exactly(QUESTION).await);
        let question = match asked.await {
            Ok(question) => question,
            Err(_) if is_done(&self.streams.inner) => return Ok(None),
            Err(why) => return Err(why),
        };
        self.turn.asked();
        let number = |at: usize| {
            let bytes = question[4 * at..][..4].try_into().expect("four bytes");
            u32::from_be_bytes(bytes)
        };
        Ok(Some(Run {
            file: number(0),
            first: number(1),
            pieces: number(2),
        }))
    }

    /// The next piece that was asked for. When this is dropped before it ends, the connection is closed.
    pub async fn give(&mut self, piece: &[u8]) -> Result<(), LinkError> {
        self.streams.say(&[&[IS_PIECE], piece]).await
    }

    /// The next piece takes a while. To be said every five seconds, so that the other side goes on waiting,
    /// see [`Delays`]. That is for the whole transfer: said at once for each of many files it is too often.
    pub async fn not_yet(&mut self) -> Result<(), LinkError> {
        self.streams.say(&[&[NOT_YET]]).await
    }

    /// Ends it. Waits until the other side knows.
    pub async fn no(mut self, no: No) {
        let mut why = No::ALL.into_iter().filter(|(_, it)| *it == no);
        let why = why.next().map_or(0, |(byte, _)| byte);
        if self.streams.say(&[&[NO, why]]).await.is_ok() {
            // The stream has no end: who knows it gives no more room back, and then it would look as if
            // nothing moved.
            let inner = &self.streams.inner;
            let patience = Patience::new(Instant::now(), given_back(inner)).at_most(LONGEST_NO);
            let _ = patient(inner, patience, inner.closed()).await;
        }
    }
}

/// How often the other side has given room back, which it does when it has read an eighth of `FILES_ROOM`.
/// What this side sends says nothing, since it sends again what nobody confirms. A machine that lies can say
/// it without having read anything. All that it gains is that this one waits.
fn given_back(connection: &endpoint::Connection) -> u64 {
    connection.stats().frame_rx.max_stream_data
}

/// `None` if `patience` ended before `what`. On a slow line all that was said before takes long, and nobody
/// can answer what has not arrived yet.
async fn patient<T>(
    connection: &endpoint::Connection,
    mut patience: Patience,
    what: impl Future<Output = T>,
) -> Option<T> {
    tokio::pin!(what);
    loop {
        match timeout_at(patience.until().into(), &mut what).await {
            Ok(done) => return Some(done),
            Err(_) if patience.goes_on(Instant::now(), given_back(connection)) => {}
            Err(_) => return None,
        }
    }
}

fn is_done(connection: &endpoint::Connection) -> bool {
    let reason = connection.close_reason();
    matches!(reason, Some(ConnectionError::ApplicationClosed(closed)) if closed.error_code == DONE.into())
}

/// The two directions of the one stream, and its connection, which ends with it.
#[derive(Debug)]
pub(crate) struct Streams {
    inner: endpoint::Connection,
    says: SendStream,
    hears: Hears,
    /// Something was cut short, so nothing may follow it.
    is_cut: bool,
}

#[derive(Debug)]
struct Hears {
    inner: endpoint::Connection,
    stream: RecvStream,
}

impl Drop for Streams {
    fn drop(&mut self) {
        close(&self.inner, 0);
    }
}

impl Streams {
    fn new(inner: endpoint::Connection, says: SendStream, stream: RecvStream) -> Self {
        let hears = Hears {
            inner: inner.clone(),
            stream,
        };
        Self {
            inner,
            says,
            hears,
            is_cut: false,
        }
    }

    /// Says for which message, and waits until the other side lets this one in.
    pub(crate) async fn begin(
        inner: endpoint::Connection,
        message: MessageId,
    ) -> Result<Self, LinkError> {
        let streams = inner.open_bi().await;
        let (says, hears) = streams.map_err(|_| why(&inner))?;
        let mut streams = Self::new(inner, says, hears);
        streams.say(&[message.as_bytes()]).await?;
        match streams.hear(async |hears| hears.byte().await).await? {
            WELCOME => Ok(streams),
            _ => Err(LinkError::OtherProtocol),
        }
    }

    pub(crate) fn inner(&self) -> &endpoint::Connection {
        &self.inner
    }

    async fn say(&mut self, parts: &[&[u8]]) -> Result<(), LinkError> {
        self.begins()?;
        for piece in parts.iter().flat_map(|part| part.chunks(PIECE)) {
            match timeout(STUCK, self.says.write_all(piece)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) => return Err(why(&self.inner)),
                Err(_) => {
                    close(&self.inner, BROKEN);
                    return Err(LinkError::Stuck);
                }
            }
        }
        self.is_cut = false;
        Ok(())
    }

    async fn hear<T>(
        &mut self,
        what: impl AsyncFnOnce(&mut Hears) -> Result<T, LinkError>,
    ) -> Result<T, LinkError> {
        self.begins()?;
        let heard = what(&mut self.hears).await;
        match heard {
            Ok(_) => self.is_cut = false,
            Err(_) => close(&self.inner, BROKEN),
        }
        heard
    }

    fn begins(&mut self) -> Result<(), LinkError> {
        if std::mem::replace(&mut self.is_cut, true) {
            close(&self.inner, BROKEN);
            return Err(why(&self.inner));
        }
        Ok(())
    }
}

impl Hears {
    async fn byte(&mut self) -> Result<u8, LinkError> {
        Ok(self.exactly(1).await?[0])
    }

    async fn exactly(&mut self, length: usize) -> Result<Vec<u8>, LinkError> {
        let mut bytes = Vec::new();
        while bytes.len() < length {
            let at_most = READ_MAX.min(length - bytes.len());
            let patience = Patience::new(Instant::now(), given_back(&self.inner));
            let chunk = self.stream.read_chunk(at_most);
            match patient(&self.inner, patience, chunk).await {
                Some(Ok(Some(chunk))) => bytes.extend_from_slice(&chunk),
                Some(_) => return Err(why(&self.inner)),
                None => return Err(LinkError::Silent),
            }
        }
        Ok(bytes)
    }
}
