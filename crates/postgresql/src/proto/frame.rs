//! Framing for PostgreSQL wire messages.
//!
//! Every message after the startup packet is framed as
//!
//! ```text
//! +--------+----------------+---------------------------+
//! | tag    | length (Int32) | body (length - 4 bytes)   |
//! +--------+----------------+---------------------------+
//!  1 byte   big endian       ...
//! ```
//!
//! The length field counts itself and the body, but **not** the tag byte.
//! A complete frame therefore occupies `1 + length` bytes.
//!
//! # Incremental decoding
//!
//! [`decode_backend_frame`] is a pure function over a borrowed byte slice. It
//! returns:
//!
//! - `Ok(None)` when more bytes are needed (an incomplete header or body);
//! - `Ok(Some(frame))` when one complete frame is available;
//! - `Err(Error::Protocol(_))` when the header proves the frame is malformed.
//!
//! The caller owns the accumulation buffer. In a typical IO loop, append the
//! bytes returned by `read` into a `Vec<u8>`, call the decoder on the whole
//! buffer, process the message, and then drain `frame.wire_len()` bytes.
//! Because the frame borrows the buffer, the buffer must not be mutated while
//! the returned message is alive. The connection layer either processes the
//! message immediately or copies the parts it needs.
//!
//! This design keeps the protocol layer sans-io and zero-copy: no socket, no
//! task, no wrapper buffer, and no per-message allocation on the happy path.

use ring_orm_db::{Error, Result};

use super::wire::Cursor;

/// A complete backend frame borrowed from the caller's input buffer.
///
/// `body` excludes the one-byte tag and the four-byte length field, so the
/// total number of bytes consumed from the input is [`BackendFrame::wire_len`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackendFrame<'a> {
    /// The message type byte, for example `b'R'` for `Authentication`.
    pub tag: u8,
    /// The message body, starting immediately after the length field.
    pub body: &'a [u8],
}

impl BackendFrame<'_> {
    /// Returns the number of wire bytes occupied by this frame.
    ///
    /// This is the number the caller advances its read buffer by after
    /// processing the message.
    pub fn wire_len(&self) -> usize {
        1 + 4 + self.body.len()
    }
}

/// Decodes one complete backend frame from the front of `input`.
///
/// The function never copies message bytes: `tag` is copied by value and
/// `body` borrows from `input`.
///
/// # Returns
///
/// - `Ok(None)` if `input` does not yet contain the full frame. Call again
///   after appending more bytes.
/// - `Ok(Some(frame))` if a complete frame is available.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when the five-byte header is complete but
/// declares an invalid length: a negative value, or a length smaller than the
/// four-byte length field itself. Trailing bytes after the first frame are
/// left untouched; the caller decodes the next frame from
/// `&input[frame.wire_len()..]`.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::decode_backend_frame;
///
/// // ParseComplete: tag '1', length 4 (the length field itself), empty body.
/// let wire = [b'1', 0, 0, 0, 4];
/// let frame = decode_backend_frame(&wire)?.expect("frame is complete");
/// assert_eq!(frame.tag, b'1');
/// assert!(frame.body.is_empty());
/// assert_eq!(frame.wire_len(), 5);
///
/// // A truncated header is not an error yet: more bytes may still arrive.
/// assert!(decode_backend_frame(&[b'1', 0, 0])?.is_none());
/// # Ok::<(), ring_orm_postgresql::Error>(())
/// ```
pub fn decode_backend_frame(input: &[u8]) -> Result<Option<BackendFrame<'_>>> {
    // Without a tag byte there is not even a partial header to inspect.
    let Some(tag) = input.first().copied() else {
        return Ok(None);
    };

    // The length field is the next four bytes. If it is not complete yet,
    // wait for more input before validating anything.
    let Some(length_bytes) = input.get(1..5) else {
        return Ok(None);
    };
    let Ok(length_bytes) = <[u8; 4]>::try_from(length_bytes) else {
        // Unreachable: `get(1..5)` returned exactly four bytes. Kept as an
        // error instead of a panic so this function is total.
        return Err(Error::Protocol(
            "internal error: backend length field is not four bytes".into(),
        ));
    };
    let declared_len = i32::from_be_bytes(length_bytes);

    let declared_len = match usize::try_from(declared_len) {
        Ok(value) => value,
        Err(_) => {
            return Err(Error::Protocol(format!(
                "backend message declares a negative length ({declared_len})"
            )));
        }
    };
    if declared_len < 4 {
        return Err(Error::Protocol(format!(
            "backend message length {declared_len} is smaller than the four-byte length field"
        )));
    }

    // `length` includes the length field and the body, but not the tag.
    let total_len = 1usize.checked_add(declared_len).ok_or_else(|| {
        Error::Protocol(format!(
            "backend message length {declared_len} does not fit in usize"
        ))
    })?;
    if input.len() < total_len {
        return Ok(None);
    }

    // Validate the range explicitly so a future change to the arithmetic
    // above cannot turn into an indexing panic.
    let Some(body) = input.get(5..total_len) else {
        return Err(Error::Protocol(
            "internal error: backend frame body lies outside the input buffer".into(),
        ));
    };

    Ok(Some(BackendFrame { tag, body }))
}

/// Returns `Ok(())` when `body` is empty, or a protocol error naming `what`.
///
/// Fixed-shape messages (for example `ParseComplete`) use this to reject
/// trailing bytes instead of silently ignoring them.
pub(crate) fn expect_empty(body: &[u8], what: &str) -> Result<()> {
    Cursor::new(body).finish(what)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_complete_frame() {
        let wire = [b'Z', 0, 0, 0, 5, b'I'];
        let frame = decode_backend_frame(&wire).unwrap().unwrap();
        assert_eq!(frame.tag, b'Z');
        assert_eq!(frame.body, b"I");
        assert_eq!(frame.wire_len(), wire.len());
    }

    #[test]
    fn waits_for_the_whole_header() {
        assert!(decode_backend_frame(&[]).unwrap().is_none());
        assert!(decode_backend_frame(b"Z").unwrap().is_none());
        assert!(decode_backend_frame(&[b'Z', 0, 0, 0]).unwrap().is_none());
    }

    #[test]
    fn waits_for_the_whole_body() {
        let wire = [b'Z', 0, 0, 0, 5, b'I'];
        assert!(decode_backend_frame(&wire[..5]).unwrap().is_none());
    }

    #[test]
    fn rejects_a_length_smaller_than_the_header() {
        let wire = [b'Z', 0, 0, 0, 3];
        let error = decode_backend_frame(&wire).unwrap_err();
        assert!(
            matches!(error, Error::Protocol(ref message) if message.contains("smaller")),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn rejects_a_negative_length() {
        let wire = [b'Z', 0xFF, 0xFF, 0xFF, 0xFF];
        let error = decode_backend_frame(&wire).unwrap_err();
        assert!(
            matches!(error, Error::Protocol(ref message) if message.contains("negative")),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn leaves_trailing_frames_for_the_next_call() {
        let wire = [b'1', 0, 0, 0, 4, b'2', 0, 0, 0, 4];
        let first = decode_backend_frame(&wire).unwrap().unwrap();
        assert_eq!(first.tag, b'1');
        let rest = &wire[first.wire_len()..];
        let second = decode_backend_frame(rest).unwrap().unwrap();
        assert_eq!(second.tag, b'2');
    }

    #[test]
    fn accepts_an_empty_body() {
        let wire = [b'1', 0, 0, 0, 4];
        let frame = decode_backend_frame(&wire).unwrap().unwrap();
        assert!(frame.body.is_empty());
        assert_eq!(frame.wire_len(), 5);
    }
}
