//! Internal byte cursor shared by the SQLite format decoders.
//!
//! Every read is bounds-checked and reports [`Error::Protocol`] on truncation;
//! nothing in this module can panic on malformed input.

use ring_orm_db::{Error, Result};

use super::varint::decode_varint;

/// A position-tracking view over an immutable byte slice.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cursor<'a> {
    input: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    /// Creates a cursor positioned at the start of `input`.
    pub(crate) fn new(input: &'a [u8]) -> Self {
        Self { input, position: 0 }
    }

    /// Returns the current byte offset.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    /// Returns the number of unread bytes.
    pub(crate) fn remaining(&self) -> usize {
        self.input.len().saturating_sub(self.position)
    }

    /// Advances the cursor by `len` bytes.
    pub(crate) fn skip(&mut self, len: usize, what: &str) -> Result<()> {
        let _ = self.take(len, what)?;
        Ok(())
    }

    /// Consumes and returns the next `len` bytes.
    pub(crate) fn take(&mut self, len: usize, what: &str) -> Result<&'a [u8]> {
        let end = self.position.checked_add(len).ok_or_else(|| {
            Error::Protocol(format!("SQLite {what} length overflows the buffer offset"))
        })?;
        let bytes = self.input.get(self.position..end).ok_or_else(|| {
            Error::Protocol(format!(
                "truncated SQLite {what}: need {len} bytes at offset {}, buffer has {}",
                self.position,
                self.input.len()
            ))
        })?;
        self.position = end;
        Ok(bytes)
    }

    /// Consumes one byte.
    pub(crate) fn u8(&mut self, what: &str) -> Result<u8> {
        let bytes = self.take(1, what)?;
        bytes
            .first()
            .copied()
            .ok_or_else(|| Error::Protocol(format!("truncated SQLite {what}: expected one byte")))
    }

    /// Consumes a big-endian `u16`.
    pub(crate) fn u16(&mut self, what: &str) -> Result<u16> {
        let bytes = self.take(2, what)?;
        let Some(chunk) = bytes.first_chunk::<2>() else {
            return Err(Error::Protocol(format!(
                "truncated SQLite {what}: expected two bytes"
            )));
        };
        Ok(u16::from_be_bytes(*chunk))
    }

    /// Consumes a big-endian `u32`.
    pub(crate) fn u32(&mut self, what: &str) -> Result<u32> {
        let bytes = self.take(4, what)?;
        let Some(chunk) = bytes.first_chunk::<4>() else {
            return Err(Error::Protocol(format!(
                "truncated SQLite {what}: expected four bytes"
            )));
        };
        Ok(u32::from_be_bytes(*chunk))
    }

    /// Consumes a SQLite varint.
    pub(crate) fn varint(&mut self, what: &str) -> Result<u64> {
        let rest = self.input.get(self.position..).ok_or_else(|| {
            Error::Protocol(format!(
                "truncated SQLite {what}: cursor is past the buffer"
            ))
        })?;
        let (value, consumed) = decode_varint(rest)
            .map_err(|err| Error::Protocol(format!("invalid SQLite {what}: {err}")))?;
        self.position = self
            .position
            .checked_add(consumed)
            .ok_or_else(|| Error::Protocol(format!("SQLite {what} offset overflows usize")))?;
        Ok(value)
    }
}

/// Converts a decoded 64-bit length or count to `usize`.
pub(crate) fn usize_from_u64(value: u64, what: &str) -> Result<usize> {
    usize::try_from(value).map_err(|_| {
        Error::Protocol(format!(
            "SQLite {what} value {value} does not fit in usize on this platform"
        ))
    })
}
