use std::time::Duration;

use bark_proto::{Frame, FrameReader};
use iroh::endpoint::{self, ConnectionError, RecvStream, SendStream, TransportErrorCode};
use tokio::time::timeout;

use crate::{LinkError, LinkKey};

/// The first byte of each stream. It tells the other side that it was let in, which the end of the
/// handshake does not.
const WELCOME: u8 = b'!';

/// Why a connection was closed, for the other side. 0 is a normal end.
pub(crate) const NOT_PAIRED: u32 = 1;
pub(crate) const BROKEN: u32 = 2;
pub(crate) const REPLACED: u32 = 3;
/// It may not fetch files now.
pub(crate) const BUSY: u32 = 4;
/// It has fetched all the files that it wanted.
pub(crate) const DONE: u32 = 5;

/// How long the other machine may need for each `PIECE` that is sent to it. Longer than it takes to
/// notice that it is gone.
const STUCK: Duration = Duration::from_secs(25);

/// Not the whole frame, which may take a slow line longer.
pub(crate) const PIECE: usize = 16 * 1024;

const READ_MAX: usize = 65_536;

/// How TLS says that there is no protocol that both speak, and that a key is not the expected one.
const NO_COMMON_PROTOCOL: u8 = 120;
const UNKNOWN_KEY: u8 = 48;

/// A connection to a paired machine. Each side has one stream for its frames, so they arrive in
/// order. It closes when it is dropped, or one of its halves.
#[derive(Debug)]
pub struct Connection {
    peer: LinkKey,
    sender: Sender,
    receiver: Receiver,
}

/// The half that sends.
#[derive(Debug)]
pub struct Sender {
    inner: endpoint::Connection,
    stream: SendStream,
    /// A frame was cut short, so nothing may follow it.
    is_cut: bool,
}

/// The half that receives.
#[derive(Debug)]
pub struct Receiver {
    inner: endpoint::Connection,
    stream: Option<RecvStream>,
    is_welcome: bool,
    reader: FrameReader,
}

impl Drop for Sender {
    fn drop(&mut self) {
        close(&self.inner, 0);
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        close(&self.inner, 0);
    }
}

impl Connection {
    pub(crate) async fn begin(
        inner: endpoint::Connection,
        peer: LinkKey,
    ) -> Result<Self, LinkError> {
        // Now it is let in. Before, it had none.
        inner.set_max_concurrent_uni_streams(1_u32.into());
        let Ok(mut stream) = inner.open_uni().await else {
            return Err(why(&inner));
        };
        if stream.write_all(&[WELCOME]).await.is_err() {
            return Err(why(&inner));
        }
        Ok(Self {
            peer,
            sender: Sender {
                inner: inner.clone(),
                stream,
                is_cut: false,
            },
            receiver: Receiver {
                inner,
                stream: None,
                is_welcome: false,
                reader: FrameReader::default(),
            },
        })
    }

    pub fn peer(&self) -> LinkKey {
        self.peer
    }

    pub(crate) fn inner(&self) -> &endpoint::Connection {
        &self.sender.inner
    }

    /// To send and receive at the same time. Two machines that both only send would wait for each
    /// other once there is no more room.
    pub fn split(self) -> (Sender, Receiver) {
        (self.sender, self.receiver)
    }

    /// See [`Sender::send`].
    pub async fn send(&mut self, frame: &Frame) -> Result<(), LinkError> {
        self.sender.send(frame).await
    }

    /// See [`Receiver::receive`].
    pub async fn receive(&mut self) -> Result<Frame, LinkError> {
        self.receiver.receive().await
    }

    /// Waits until the other side has said that this machine is let in.
    pub(crate) async fn welcomed(&mut self) -> Result<(), LinkError> {
        self.receiver.welcomed().await
    }
}

impl Sender {
    /// Ends when the frame is on its way, not when it has arrived. When this is dropped before it
    /// ends, the connection cannot send any more. A machine that takes less than 16 KiB in 25 seconds
    /// loses the connection.
    pub async fn send(&mut self, frame: &Frame) -> Result<(), LinkError> {
        let bytes = frame.encode()?;
        if std::mem::replace(&mut self.is_cut, true) {
            close(&self.inner, BROKEN);
            return Err(why(&self.inner));
        }
        for piece in bytes.chunks(PIECE) {
            match timeout(STUCK, self.stream.write_all(piece)).await {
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
}

impl Receiver {
    /// The next frame. After an error the connection is closed. Nothing is lost when this is dropped
    /// before it ends.
    pub async fn receive(&mut self) -> Result<Frame, LinkError> {
        let received = self.next().await;
        if received.is_err() {
            close(&self.inner, BROKEN);
        }
        received
    }

    async fn next(&mut self) -> Result<Frame, LinkError> {
        self.welcomed().await?;
        loop {
            let frame = self.reader.next_frame()?;
            // What had arrived before this side closed, for example because the pairing ended.
            if let Some(ConnectionError::LocallyClosed) = self.inner.close_reason() {
                return Err(LinkError::Lost);
            }
            if let Some(frame) = frame {
                return Ok(frame);
            }
            let bytes = self.read(READ_MAX).await?;
            self.reader.push(&bytes);
        }
    }

    async fn welcomed(&mut self) -> Result<(), LinkError> {
        if !self.is_welcome {
            if self.read(1).await? != [WELCOME] {
                return Err(LinkError::OtherProtocol);
            }
            self.is_welcome = true;
        }
        Ok(())
    }

    async fn read(&mut self, at_most: usize) -> Result<Vec<u8>, LinkError> {
        if self.stream.is_none() {
            let stream = self.inner.accept_uni().await;
            self.stream = Some(stream.map_err(|_| why(&self.inner))?);
        }
        let stream = self.stream.as_mut().expect("it is there now");
        match stream.read_chunk(at_most).await {
            Ok(Some(chunk)) => Ok(chunk.to_vec()),
            _ => Err(why(&self.inner)),
        }
    }
}

/// Not if it has already ended: then a close would hide why, and what had still arrived.
pub(crate) fn close(connection: &endpoint::Connection, why: u32) {
    if connection.close_reason().is_none() {
        connection.close(why.into(), b"");
    }
}

pub(crate) fn why(connection: &endpoint::Connection) -> LinkError {
    connection
        .close_reason()
        .map_or(LinkError::Lost, |reason| meaning(&reason))
}

/// Without the other side's own words, because nobody has checked them.
pub(crate) fn meaning(reason: &ConnectionError) -> LinkError {
    match reason {
        ConnectionError::TimedOut => LinkError::Silent,
        ConnectionError::ApplicationClosed(closed) if closed.error_code == NOT_PAIRED.into() => {
            LinkError::Refused
        }
        ConnectionError::ApplicationClosed(closed) if closed.error_code == REPLACED.into() => {
            LinkError::Replaced
        }
        ConnectionError::ApplicationClosed(closed) if closed.error_code == BUSY.into() => {
            LinkError::Busy
        }
        ConnectionError::ConnectionClosed(closed)
            if closed.error_code == TransportErrorCode::crypto(NO_COMMON_PROTOCOL) =>
        {
            LinkError::OtherProtocol
        }
        ConnectionError::TransportError(error)
            if error.code == TransportErrorCode::crypto(UNKNOWN_KEY) =>
        {
            LinkError::OtherMachine
        }
        _ => LinkError::Lost,
    }
}
