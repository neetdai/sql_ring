//! Message framing over any completion-based stream.

use bytes::BytesMut;
use postgres_protocol::message::backend::Message;
use sql_ring_core::{Buffered, Io};

use crate::error::PgError;

/// A PostgreSQL message stream: buffered reads, reused write buffer.
///
/// Both halves matter on io_uring: reads are zero-copy because the parser works
/// directly on the receive buffer, and writes reuse one `BytesMut` across
/// requests so a steady-state query allocates nothing for framing.
pub(crate) struct PgStream<I: Io> {
    buffered: Buffered<I>,
    out: BytesMut,
}

impl<I: Io> PgStream<I> {
    pub(crate) fn new(io: I) -> Self {
        Self {
            buffered: Buffered::new(io),
            out: BytesMut::new(),
        }
    }

    /// Encode one or more frontend messages into the reusable buffer and send
    /// them with a single write.
    pub(crate) async fn send<F>(&mut self, encode: F) -> Result<(), PgError>
    where
        F: FnOnce(&mut BytesMut) -> Result<(), PgError>,
    {
        self.out.clear();
        encode(&mut self.out)?;
        let frame = std::mem::take(&mut self.out);
        self.out = self.buffered.write_all(frame).await?;
        Ok(())
    }

    /// Read exactly one backend message.
    ///
    /// `Message::parse` consumes a complete frame from the buffer and tells the
    /// caller how much more it needs otherwise, so this is a fill loop rather
    /// than a copy loop.
    pub(crate) async fn read_message(&mut self) -> Result<Message, PgError> {
        loop {
            match Message::parse(self.buffered.buffer_mut()) {
                Ok(Some(message)) => return Ok(message),
                Ok(None) => {}
                Err(error) => {
                    return Err(PgError::Protocol(format!(
                        "the server sent an invalid message: {error}"
                    )));
                }
            }
            let read = self.buffered.fill().await?;
            if read == 0 {
                return Err(PgError::Protocol(
                    "the server closed the connection unexpectedly".to_owned(),
                ));
            }
        }
    }

    /// Half-close the underlying transport.
    pub(crate) async fn shutdown(&mut self) -> Result<(), PgError> {
        self.buffered.shutdown().await.map_err(Into::into)
    }

    /// Unwrap the transport, discarding buffered bytes.
    #[allow(dead_code)]
    pub(crate) fn into_inner(self) -> I {
        self.buffered.into_inner()
    }
}
