//! Completion-based I/O.
//!
//! Both `compio` and `tokio-uring` share one defining property: a read or a
//! write *takes ownership* of the buffer and hands it back when the kernel is
//! done. [`Io`] encodes exactly that and nothing else, so a protocol
//! implementation written against it runs unchanged on either runtime – and on
//! the in-memory transport used by tests.

use std::future::Future;
use std::io;

use bytes::BytesMut;

/// The outcome of a completion-based operation: the I/O result plus the buffer
/// that was handed to the kernel, returned to the caller.
pub type BufResult<T, B> = (io::Result<T>, B);

/// Default read chunk size, in bytes.
pub const DEFAULT_CHUNK_SIZE: usize = 8 * 1024;

/// A duplex byte stream whose operations take ownership of the buffer.
///
/// Implementors are transports: a TCP socket behind a runtime adapter, a TLS
/// wrapper, or an in-memory pipe. The futures borrow `self`, so operations on
/// one connection are serialised by the type system; a protocol that needs
/// concurrent reads and writes splits the transport in two.
pub trait Io {
    /// Read into `buffer`, returning how many bytes were read.
    ///
    /// `0` means end of stream (the peer closed its side).
    fn read(&mut self, buffer: BytesMut) -> impl Future<Output = BufResult<usize, BytesMut>>;

    /// Write bytes from `buffer`, returning how many bytes were written.
    ///
    /// Short writes are allowed and must be handled by the caller; see
    /// [`Buffered::write_all`].
    fn write(&mut self, buffer: BytesMut) -> impl Future<Output = BufResult<usize, BytesMut>>;

    /// Half-close the stream (send FIN) and wait for the shutdown to complete.
    fn shutdown(&mut self) -> impl Future<Output = io::Result<()>>;
}

/// A buffered, completion-based byte stream.
///
/// Keeps one reusable read buffer and hands write buffers back so that a
/// request/response protocol can build and parse frames with a single
/// allocation per connection. No byte is copied between the socket and the
/// protocol parser.
#[derive(Debug)]
pub struct Buffered<I> {
    io: I,
    read: BytesMut,
    chunk_size: usize,
}

impl<I> Buffered<I> {
    /// Wrap `io`, reading in chunks of [`DEFAULT_CHUNK_SIZE`].
    pub fn new(io: I) -> Self {
        Self::with_chunk_size(io, DEFAULT_CHUNK_SIZE)
    }

    /// Wrap `io`, reading in chunks of `chunk_size` bytes.
    pub fn with_chunk_size(io: I, chunk_size: usize) -> Self {
        Self {
            io,
            read: BytesMut::with_capacity(chunk_size),
            chunk_size: chunk_size.max(1),
        }
    }

    /// Borrow the underlying transport.
    pub fn get_ref(&self) -> &I {
        &self.io
    }

    /// Mutably borrow the underlying transport.
    pub fn get_mut(&mut self) -> &mut I {
        &mut self.io
    }

    /// Unwrap the transport, discarding buffered input.
    pub fn into_inner(self) -> I {
        self.io
    }

    /// The bytes that have been read from the transport but not consumed yet.
    pub fn buffer(&self) -> &BytesMut {
        &self.read
    }

    /// Mutable access to the unconsumed bytes, for a protocol parser that
    /// consumes frames in place (for example `postgres_protocol::Message::parse`).
    pub fn buffer_mut(&mut self) -> &mut BytesMut {
        &mut self.read
    }

    /// How many bytes are buffered and not consumed yet.
    pub fn buffered(&self) -> usize {
        self.read.len()
    }
}

impl<I: Io> Buffered<I> {
    /// Read at least one more byte from the transport into the buffer.
    ///
    /// Returns the number of bytes read; `0` means end of stream.
    pub async fn fill(&mut self) -> io::Result<usize> {
        self.read.reserve(self.chunk_size);
        // Hand the spare tail of the read buffer to the kernel. `split_off`
        // keeps a single allocation: after the operation the tail is spliced
        // back with `unsplit`, still without copying.
        let spare = self.read.split_off(self.read.len());
        let (result, mut chunk) = self.io.read(spare).await;
        let read = result?;
        if chunk.len() < read {
            // The transport reported more bytes than the returned buffer
            // holds. Refuse to invent a length; this is a transport bug.
            return Err(io::Error::other(
                "transport returned fewer buffered bytes than the read count",
            ));
        }
        chunk.truncate(read);
        self.read.unsplit(chunk);
        Ok(read)
    }

    /// Write every byte of `buffer`, returning the buffer for reuse.
    ///
    /// The returned buffer is empty; retaining it lets a caller avoid one
    /// allocation per request (clear it and frame the next request).
    pub async fn write_all(&mut self, mut buffer: BytesMut) -> io::Result<BytesMut> {
        while !buffer.is_empty() {
            let (result, mut chunk) = self.io.write(buffer).await;
            let written = result?;
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write the whole buffer",
                ));
            }
            if written > chunk.len() {
                return Err(io::Error::other(
                    "transport reported more written bytes than the buffer holds",
                ));
            }
            // Drop the written prefix; the remainder stays in the same
            // allocation and becomes the next write.
            buffer = chunk.split_off(written);
        }
        Ok(buffer)
    }

    /// Half-close the transport.
    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.io.shutdown().await
    }
}
