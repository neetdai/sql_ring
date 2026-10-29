//! An in-memory completion-based byte stream.
//!
//! [`Duplex`] implements [`Io`] over two shared byte buffers, which makes it a
//! drop-in replacement for a TCP socket in protocol tests: create a pair, run
//! the client on one end and a scripted server on the other, on the same
//! executor. It is also the cheapest way to prove that a driver only depends on
//! the `Io` abstraction.

use std::future::Future;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use bytes::BytesMut;
use sql_ring_core::Io;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Client,
    Server,
}

#[derive(Debug)]
struct State {
    to_server: BytesMut,
    to_client: BytesMut,
    client_waker: Option<Waker>,
    server_waker: Option<Waker>,
    client_open: bool,
    server_open: bool,
}
/// One end of an in-memory pipe. Create both ends with [`Duplex::pair`].
#[derive(Debug)]
pub struct Duplex {
    inner: Arc<Mutex<State>>,
    side: Side,
}

impl Duplex {
    /// Create a connected client/server pair.
    pub fn pair() -> (Self, Self) {
        let inner = Arc::new(Mutex::new(State {
            to_server: BytesMut::new(),
            to_client: BytesMut::new(),
            client_waker: None,
            server_waker: None,
            client_open: true,
            server_open: true,
        }));
        (
            Self {
                inner: Arc::clone(&inner),
                side: Side::Client,
            },
            Self {
                inner,
                side: Side::Server,
            },
        )
    }

    /// Whether the other end has been dropped or shut down.
    pub fn is_peer_closed(&self) -> bool {
        let state = lock(&self.inner);
        match self.side {
            Side::Client => !state.server_open,
            Side::Server => !state.client_open,
        }
    }

    /// Bytes written by this side that the peer has not read yet.
    pub fn buffered_to_peer(&self) -> usize {
        let state = lock(&self.inner);
        match self.side {
            Side::Client => state.to_server.len(),
            Side::Server => state.to_client.len(),
        }
    }

    fn wake_peer(&self, state: &mut State) {
        let waker = match self.side {
            Side::Client => state.server_waker.take(),
            Side::Server => state.client_waker.take(),
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn close_side(&self, state: &mut State) {
        match self.side {
            Side::Client => state.client_open = false,
            Side::Server => state.server_open = false,
        }
    }
}

impl Drop for Duplex {
    fn drop(&mut self) {
        let mut state = lock(&self.inner);
        self.close_side(&mut state);
        self.wake_peer(&mut state);
    }
}

impl Io for Duplex {
    fn read(
        &mut self,
        mut buffer: BytesMut,
    ) -> impl Future<Output = (io::Result<usize>, BytesMut)> {
        let inner = Arc::clone(&self.inner);
        let side = self.side;
        async move {
            let result = std::future::poll_fn(|cx| poll_read(&inner, side, cx, &mut buffer)).await;
            (result, buffer)
        }
    }

    fn write(&mut self, buffer: BytesMut) -> impl Future<Output = (io::Result<usize>, BytesMut)> {
        let inner = Arc::clone(&self.inner);
        let side = self.side;
        async move {
            let written = buffer.len();
            let waker = {
                let mut guard = lock(&inner);
                let state = &mut *guard;
                let (outbound, peer_waker) = match side {
                    Side::Client => (&mut state.to_server, &mut state.server_waker),
                    Side::Server => (&mut state.to_client, &mut state.client_waker),
                };
                outbound.extend_from_slice(&buffer);
                peer_waker.take()
            };
            if let Some(waker) = waker {
                waker.wake();
            }
            (Ok(written), buffer)
        }
    }

    fn shutdown(&mut self) -> impl Future<Output = io::Result<()>> {
        let inner = Arc::clone(&self.inner);
        let side = self.side;
        async move {
            let mut guard = lock(&inner);
            let state = &mut *guard;
            match side {
                Side::Client => state.client_open = false,
                Side::Server => state.server_open = false,
            }
            let waker = match side {
                Side::Client => state.server_waker.take(),
                Side::Server => state.client_waker.take(),
            };
            drop(guard);
            if let Some(waker) = waker {
                waker.wake();
            }
            Ok(())
        }
    }
}

fn poll_read(
    inner: &Arc<Mutex<State>>,
    side: Side,
    cx: &mut Context<'_>,
    buffer: &mut BytesMut,
) -> Poll<io::Result<usize>> {
    let mut guard = lock(inner);
    let state = &mut *guard;
    let (inbound, peer_open, reader_waker) = match side {
        Side::Client => (
            &mut state.to_client,
            state.server_open,
            &mut state.client_waker,
        ),
        Side::Server => (
            &mut state.to_server,
            state.client_open,
            &mut state.server_waker,
        ),
    };

    if !inbound.is_empty() {
        if buffer.capacity() == buffer.len() {
            buffer.reserve(1024);
        }
        let space = buffer.capacity() - buffer.len();
        let take = inbound.len().min(space);
        let chunk = inbound.split_to(take);
        buffer.extend_from_slice(&chunk);
        return Poll::Ready(Ok(take));
    }
    if !peer_open {
        return Poll::Ready(Ok(0));
    }
    *reader_waker = Some(cx.waker().clone());
    Poll::Pending
}
