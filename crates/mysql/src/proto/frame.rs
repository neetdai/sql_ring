//! Framing for MySQL packets.
//!
//! Every packet starts with a four-byte header:
//!
//! ```text
//! +--------------------------+---------------+
//! | payload length (24 bits) | sequence id   |
//! +--------------------------+---------------+
//!   little endian              1 byte
//! ```
//!
//! The sequence id is shared by both directions of one command/response
//! exchange: a client begins a command with sequence `0`, and every packet in
//! either direction increments it by one. The framing layer only reads and
//! writes the header; the connection layer owns sequence validation.
//!
//! A payload of exactly [`MAX_PACKET_PAYLOAD`] bytes signals that the logical
//! message continues in the next packet. [`decode_packet`] returns each packet
//! separately so the caller can assemble continuations; [`encode_packet`] and
//! the typed encoders only emit complete single-packet messages and reject
//! payloads that would require continuation or splitting.
//!
//! # Incremental decoding
//!
//! [`decode_packet`] is a pure function over a borrowed byte slice. It returns
//! `Ok(None)` when more bytes are needed, `Ok(Some((packet, consumed)))` for
//! one complete packet, and never allocates or copies the payload.

use ring_orm_db::{Error, Result};

use super::wire::MAX_PACKET_PAYLOAD;

/// One complete MySQL packet borrowed from the caller's input buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet<'a> {
    /// The sequence id from the packet header.
    pub sequence_id: u8,
    /// The payload bytes; the four-byte header is excluded.
    pub payload: &'a [u8],
}

impl Packet<'_> {
    /// Returns the number of wire bytes occupied by this packet.
    ///
    /// This is the number the caller advances its read buffer by after
    /// processing the packet.
    pub fn wire_len(&self) -> usize {
        4 + self.payload.len()
    }

    /// Returns `true` when the payload length marks a continuation packet.
    pub fn is_continuation(&self) -> bool {
        self.payload.len() == MAX_PACKET_PAYLOAD
    }
}

/// Decodes one complete packet from the front of `input`.
///
/// The payload borrows from `input`; no bytes are copied.
///
/// # Returns
///
/// - `Ok(None)` when the input does not yet contain the whole packet header or
///   payload. Call again after appending more bytes.
/// - `Ok(Some((packet, consumed)))` when one complete packet is available.
///   Trailing bytes after it are left untouched for the next call.
///
/// # Errors
///
/// Returns [`Error::Protocol`] only if the packet length cannot be added to the
/// header size. The 24-bit length field itself cannot be negative, so every
/// complete packet is structurally valid at this layer.
pub fn decode_packet(input: &[u8]) -> Result<Option<(Packet<'_>, usize)>> {
    let Some(&[len0, len1, len2, sequence_id]) = input.get(..4) else {
        return Ok(None);
    };
    let payload_len = usize::from(len0) | (usize::from(len1) << 8) | (usize::from(len2) << 16);
    let Some(total) = payload_len.checked_add(4) else {
        return Err(Error::Protocol(format!(
            "packet payload length {payload_len} does not fit in usize"
        )));
    };
    let Some(payload) = input.get(4..total) else {
        return Ok(None);
    };
    Ok(Some((
        Packet {
            sequence_id,
            payload,
        },
        total,
    )))
}

/// Appends a complete single-packet message to `buf`.
///
/// `payload` is copied directly into `buf`; no intermediate buffer is created.
/// The packet header is written with the given `sequence_id`.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `payload.len()` is at least
/// [`MAX_PACKET_PAYLOAD`]. Such a payload is either the first half of a
/// multi-packet message or needs to be split; this encoder does not emit
/// continuations. On error `buf` is unchanged.
///
/// # Examples
///
/// ```
/// use ring_orm_mysql::proto::encode_packet;
///
/// let mut out = Vec::new();
/// encode_packet(&mut out, 7, b"abc")?;
/// assert_eq!(out, [3, 0, 0, 7, b'a', b'b', b'c']);
/// # Ok::<(), ring_orm_mysql::Error>(())
/// ```
pub fn encode_packet(buf: &mut Vec<u8>, sequence_id: u8, payload: &[u8]) -> Result<()> {
    if payload.len() >= MAX_PACKET_PAYLOAD {
        return Err(Error::Protocol(format!(
            "MySQL payload of {} bytes is too large for a single packet; split it and advance the sequence id",
            payload.len()
        )));
    }
    // The payload check happens before any modification, so `buf` is unchanged
    // on the error path.
    let Some(total) = payload.len().checked_add(4) else {
        return Err(Error::Protocol(format!(
            "MySQL packet of {} payload bytes does not fit in usize",
            payload.len()
        )));
    };
    buf.reserve(total);
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| Error::Protocol("MySQL payload length does not fit in u32".into()))?;
    let [len0, len1, len2, _] = payload_len.to_le_bytes();
    buf.extend_from_slice(&[len0, len1, len2, sequence_id]);
    buf.extend_from_slice(payload);
    Ok(())
}

/// Appends a packet whose payload is produced by `body`, restoring `buf` on
/// failure.
///
/// This is the shared helper behind every typed encoder. It reserves a header,
/// lets the caller append the payload directly to `buf`, then fills the header
/// with the payload length and `sequence_id`.
pub(crate) fn packet(
    buf: &mut Vec<u8>,
    sequence_id: u8,
    body: impl FnOnce(&mut Vec<u8>) -> Result<()>,
) -> Result<()> {
    let start = buf.len();
    buf.extend_from_slice(&[0; 4]);

    let result = body(buf).and_then(|()| {
        let payload_start = start.checked_add(4).ok_or_else(|| {
            Error::Protocol("MySQL packet buffer offset overflows usize".into())
        })?;
        let payload_len = buf.len().checked_sub(payload_start).ok_or_else(|| {
            Error::Protocol("internal error: MySQL packet header is shorter than four bytes".into())
        })?;
        if payload_len >= MAX_PACKET_PAYLOAD {
            return Err(Error::Protocol(format!(
                "MySQL payload of {payload_len} bytes is too large for a single packet; split it and advance the sequence id"
            )));
        }
        let payload_len = u32::try_from(payload_len)
            .map_err(|_| Error::Protocol("MySQL payload length does not fit in u32".into()))?;
        let [len0, len1, len2, _] = payload_len.to_le_bytes();
        let Some(header_end) = start.checked_add(4) else {
            return Err(Error::Protocol(
                "MySQL packet header offset overflows usize".into(),
            ));
        };
        let Some(header) = buf.get_mut(start..header_end) else {
            return Err(Error::Protocol(
                "internal error: MySQL packet header lies outside the buffer".into(),
            ));
        };
        header.copy_from_slice(&[len0, len1, len2, sequence_id]);
        Ok(())
    });

    if result.is_err() {
        buf.truncate(start);
    }
    result
}
