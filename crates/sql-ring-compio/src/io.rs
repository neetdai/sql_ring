//! An [`Io`] implementation over a compio TCP stream.

use std::io;

use bytes::BytesMut;
use compio::io::{AsyncRead, AsyncWrite};
use compio::net::TcpStream;
use sql_ring_core::{BufResult, Io};

/// A completion-based byte stream backed by `compio`.
///
/// Reads and writes hand the `BytesMut` to the kernel and hand it back, which
/// compio does natively; no copy is needed between this type and the runtime.
#[derive(Debug)]
pub struct CompioIo {
    stream: TcpStream,
}

impl CompioIo {
    /// Wrap a compio TCP stream.
    pub fn new(stream: TcpStream) -> Self {
        Self { stream }
    }

    /// Borrow the underlying stream (for socket options or peer addresses).
    pub fn get_ref(&self) -> &TcpStream {
        &self.stream
    }

    /// Unwrap the stream.
    pub fn into_inner(self) -> TcpStream {
        self.stream
    }
}

impl Io for CompioIo {
    async fn read(&mut self, buffer: BytesMut) -> BufResult<usize, BytesMut> {
        // `compio_buf::BufResult` is a struct; `Io` speaks plain tuples.
        AsyncRead::read(&mut self.stream, buffer).await.into()
    }

    async fn write(&mut self, buffer: BytesMut) -> BufResult<usize, BytesMut> {
        AsyncWrite::write(&mut self.stream, buffer).await.into()
    }

    async fn shutdown(&mut self) -> io::Result<()> {
        AsyncWrite::shutdown(&mut self.stream).await
    }
}
