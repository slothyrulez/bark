//! The input of `bark mcp`, which knows when it is closed: then the session is over, although calls may still be under way.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, ready};

use tokio::io::{AsyncRead, ReadBuf, Stdin};

#[derive(Clone, Default)]
pub struct Closed(Arc<AtomicBool>);

impl Closed {
    pub fn is_so(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

pub struct Input {
    pub from: Stdin,
    pub closed: Closed,
}

impl AsyncRead for Input {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        into: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = into.filled().len();
        let read = ready!(Pin::new(&mut self.from).poll_read(context, into));
        if into.remaining() > 0 && into.filled().len() == before {
            self.closed.0.store(true, Ordering::Relaxed);
        }
        Poll::Ready(read)
    }
}
