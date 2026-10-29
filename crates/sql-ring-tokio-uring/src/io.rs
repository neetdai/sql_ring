//! An [`Io`] implementation over a tokio-uring TCP stream.

use std::io;
use std::net::Shutdown;

use bytes::BytesMut;
use sql_ring_core::{BufResult, Io};
use tokio_uring::net::TcpStream;

/// A completion-based byte stream backed by `tokio-uring`.
pub struct TokioUringIo {
    stream: TcpStream,
}

impl std::fmt::Debug for TokioUringIo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `tokio_uring::net::TcpStream` is not `Debug`, so describe the wrapper
        // by itself rather than printing the socket.
        f.debug_struct("TokioUringIo").finish_non_exhaustive()
    }
}

impl TokioUringIo {
    /// Wrap a tokio-uring TCP stream.
    pub fn new(stream: TcpStream) -> Self {
        Self { stream }
    }

    /// Borrow the underlying stream.
    pub fn get_ref(&self) -> &TcpStream {
        &self.stream
    }

    /// Unwrap the stream.
    pub fn into_inner(self) -> TcpStream {
        self.stream
    }
}

impl Io for TokioUringIo {
    async fn read(&mut self, buffer: BytesMut) -> BufResult<usize, BytesMut> {
        self.stream.read(buffer).await
    }

    async fn write(&mut self, buffer: BytesMut) -> BufResult<usize, BytesMut> {
        // tokio-uring returns an unsubmitted operation; submitting is what
        // actually hands the buffer to the ring.
        self.stream.write(buffer).submit().await
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Both)
    }
}
