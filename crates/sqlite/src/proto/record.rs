//! The SQLite record format.
//!
//! A record is a header followed by values. The header starts with a varint
//! giving the header's total size in bytes (including that varint), followed
//! by one serial-type varint per column. The body stores the values back to
//! back in column order, with a width determined by each serial type:
//!
//! | Serial type | Value |
//! | --- | --- |
//! | 0 | `NULL` |
//! | 1, 2, 3, 4 | big-endian signed integer of 1, 2, 3, or 4 bytes |
//! | 5 | 6-byte big-endian signed integer |
//! | 6 | 8-byte big-endian signed integer |
//! | 7 | 8-byte IEEE-754 big-endian float |
//! | 8 | integer 0 |
//! | 9 | integer 1 |
//! | 10, 11 | reserved; rejected |
//! | N ≥ 12 even | BLOB of `(N - 12) / 2` bytes |
//! | N ≥ 13 odd | TEXT of `(N - 13) / 2` bytes |
//!
//! [`Record::parse`] validates the complete header and checks that the body is
//! exactly as long as the serial types describe. Iteration then borrows values
//! from the payload without copying.

use core::iter::FusedIterator;

use ring_orm_db::{Error, Result};

use super::cursor::{Cursor, usize_from_u64};

/// One value decoded from a record.
///
/// `Text` and `Blob` borrow the record body. Text is returned as raw bytes in
/// the database encoding, which the database header records separately.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
    /// SQL `NULL` (serial type 0).
    Null,
    /// A signed integer (serial types 1–6, 8, 9).
    Integer(i64),
    /// An IEEE-754 double (serial type 7).
    Real(f64),
    /// A text value (odd serial types ≥ 13), still encoded in the database
    /// text encoding.
    Text(&'a [u8]),
    /// A binary blob (even serial types ≥ 12).
    Blob(&'a [u8]),
}

/// A validated view of a record.
///
/// The record borrows its payload; values are iterated with [`Record::iter`].
#[derive(Debug, Clone, Copy)]
pub struct Record<'a> {
    serial_types: &'a [u8],
    body: &'a [u8],
    column_count: usize,
}

impl<'a> Record<'a> {
    /// Parses and validates a record payload.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when the header-size varint is truncated or
    /// smaller than its own varint, the header extends past the payload, a
    /// serial type is reserved (10 or 11) or truncated, or the body length
    /// differs from the total width described by the serial types.
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(payload);
        let header_size =
            usize_from_u64(cursor.varint("record header size")?, "record header size")?;
        let size_varint_len = cursor.position();
        if header_size < size_varint_len {
            return Err(Error::Protocol(format!(
                "invalid SQLite record: header size {header_size} is smaller than its own varint ({size_varint_len} bytes)"
            )));
        }
        let Some(serial_types) = payload.get(size_varint_len..header_size) else {
            return Err(Error::Protocol(format!(
                "invalid SQLite record: header size {header_size} exceeds payload length {}",
                payload.len()
            )));
        };
        let Some(body) = payload.get(header_size..) else {
            return Err(Error::Protocol(format!(
                "invalid SQLite record: header size {header_size} exceeds payload length {}",
                payload.len()
            )));
        };

        let mut types = Cursor::new(serial_types);
        let mut body_len = 0u64;
        let mut column_count = 0usize;
        while types.remaining() > 0 {
            let serial = types.varint("record serial type")?;
            let len = value_len(serial)?;
            body_len = body_len.checked_add(len).ok_or_else(|| {
                Error::Protocol("invalid SQLite record: described body length overflows u64".into())
            })?;
            column_count = column_count.checked_add(1).ok_or_else(|| {
                Error::Protocol("invalid SQLite record: column count overflows usize".into())
            })?;
        }

        let available = u64::try_from(body.len())
            .map_err(|_| Error::Protocol("SQLite record body length does not fit in u64".into()))?;
        if body_len != available {
            return Err(Error::Protocol(format!(
                "invalid SQLite record: body has {available} bytes but its serial types describe {body_len}"
            )));
        }

        Ok(Self {
            serial_types,
            body,
            column_count,
        })
    }

    /// Returns the number of columns in this record.
    pub fn len(&self) -> usize {
        self.column_count
    }

    /// Returns `true` when the record has no columns.
    pub fn is_empty(&self) -> bool {
        self.column_count == 0
    }

    /// Iterates over the record values in column order.
    pub fn iter(&self) -> RecordIter<'a> {
        RecordIter {
            types: Cursor::new(self.serial_types),
            body: Cursor::new(self.body),
            remaining: self.column_count,
        }
    }

    /// Returns the value at `index`, or `None` when out of range.
    ///
    /// SQL `NULL` is [`Value::Null`], not `None`.
    pub fn get(&self, index: usize) -> Option<Value<'a>> {
        self.iter().nth(index)
    }
}

/// Iterator over the values of a [`Record`].
///
/// Because [`Record::parse`] already validated the layout, this iterator stops
/// only after yielding exactly the record's columns; internally it defensively
/// stops if the cursor ever fails.
#[derive(Debug, Clone)]
pub struct RecordIter<'a> {
    types: Cursor<'a>,
    body: Cursor<'a>,
    remaining: usize,
}

impl<'a> Iterator for RecordIter<'a> {
    type Item = Value<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let serial = match self.types.varint("record serial type") {
            Ok(serial) => serial,
            Err(_) => {
                self.remaining = 0;
                return None;
            }
        };
        let value = match decode_value(serial, &mut self.body) {
            Ok(value) => value,
            Err(_) => {
                self.remaining = 0;
                return None;
            }
        };
        self.remaining -= 1;
        Some(value)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for RecordIter<'_> {}

impl FusedIterator for RecordIter<'_> {}

/// Returns the body width in bytes described by `serial`.
fn value_len(serial: u64) -> Result<u64> {
    match serial {
        0 | 8 | 9 => Ok(0),
        1 => Ok(1),
        2 => Ok(2),
        3 => Ok(3),
        4 => Ok(4),
        5 => Ok(6),
        6 | 7 => Ok(8),
        10 | 11 => Err(Error::Protocol(format!(
            "invalid SQLite record: serial type {serial} is reserved"
        ))),
        n if n % 2 == 0 => Ok((n - 12) / 2),
        n => Ok((n - 13) / 2),
    }
}

/// Decodes one value according to `serial`.
fn decode_value<'a>(serial: u64, body: &mut Cursor<'a>) -> Result<Value<'a>> {
    match serial {
        0 => Ok(Value::Null),
        1 => Ok(Value::Integer(read_signed(body, 1)?)),
        2 => Ok(Value::Integer(read_signed(body, 2)?)),
        3 => Ok(Value::Integer(read_signed(body, 3)?)),
        4 => Ok(Value::Integer(read_signed(body, 4)?)),
        5 => Ok(Value::Integer(read_signed(body, 6)?)),
        6 => Ok(Value::Integer(read_signed(body, 8)?)),
        7 => {
            let bytes = body.take(8, "real value")?;
            let Some(chunk) = bytes.first_chunk::<8>() else {
                return Err(Error::Protocol(
                    "truncated SQLite real value: expected eight bytes".into(),
                ));
            };
            Ok(Value::Real(f64::from_bits(u64::from_be_bytes(*chunk))))
        }
        8 => Ok(Value::Integer(0)),
        9 => Ok(Value::Integer(1)),
        10 | 11 => Err(Error::Protocol(format!(
            "invalid SQLite record: serial type {serial} is reserved"
        ))),
        n if n % 2 == 0 => {
            let len = usize_from_u64((n - 12) / 2, "blob length")?;
            Ok(Value::Blob(body.take(len, "blob value")?))
        }
        n => {
            let len = usize_from_u64((n - 13) / 2, "text length")?;
            Ok(Value::Text(body.take(len, "text value")?))
        }
    }
}

/// Reads a big-endian two's-complement integer of `len` bytes (1, 2, 3, 4, 6,
/// or 8) and sign-extends it to `i64`.
fn read_signed(body: &mut Cursor<'_>, len: usize) -> Result<i64> {
    if len == 0 || len > 8 {
        return Err(Error::Protocol(format!(
            "invalid SQLite integer width {len}: expected 1 through 8 bytes"
        )));
    }
    let bytes = body.take(len, "integer value")?;
    let mut value = 0u64;
    for &byte in bytes {
        value = (value << 8) | u64::from(byte);
    }
    let shift = (8 - len) * 8;
    Ok(((value << shift) as i64) >> shift)
}
