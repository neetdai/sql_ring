//! SQLite variable-length integers.
//!
//! A SQLite varint is 1 to 9 bytes, big-endian, with seven value bits in each
//! of the first eight bytes and eight value bits in the ninth byte. The high
//! bit of each of the first eight bytes is a continuation flag; the high bit
//! of the ninth byte is part of the value.
//!
//! Varints are used for record header sizes, serial types, payload sizes,
//! rowids, and B-tree keys.

use ring_orm_db::{Error, Result};

/// Maximum number of bytes a SQLite varint occupies.
pub const MAX_VARINT_BYTES: usize = 9;

/// Decodes one SQLite varint from the front of `input`.
///
/// Returns the value and the number of bytes consumed. A value occupies at
/// most [`MAX_VARINT_BYTES`] bytes; the ninth byte terminates the varint
/// regardless of its high bit.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `input` ends before the varint is
/// complete.
///
/// # Examples
///
/// ```
/// use ring_orm_sqlite::proto::decode_varint;
///
/// assert_eq!(decode_varint(&[0x00])?, (0, 1));
/// assert_eq!(decode_varint(&[0x81, 0x00])?, (128, 2));
/// # Ok::<(), ring_orm_sqlite::Error>(())
/// ```
pub fn decode_varint(input: &[u8]) -> Result<(u64, usize)> {
    let mut value = 0u64;
    let mut index = 0usize;
    while index < 8 {
        let Some(&byte) = input.get(index) else {
            return Err(Error::Protocol(
                "truncated SQLite varint before its terminating byte".into(),
            ));
        };
        index += 1;
        value = (value << 7) | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Ok((value, index));
        }
    }
    let Some(&byte) = input.get(8) else {
        return Err(Error::Protocol(
            "truncated SQLite varint: the ninth byte is missing".into(),
        ));
    };
    value = (value << 8) | u64::from(byte);
    Ok((value, MAX_VARINT_BYTES))
}
