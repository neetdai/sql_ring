//! Result-set row decoding for the text and binary protocols.
//!
//! Both row kinds alias values directly into the row packet:
//!
//! - text rows are sequences of length-encoded strings or `0xFB` NULL markers;
//! - binary rows start with `0x00`, a NULL bitmap, then type-encoded values.
//!
//! `BinaryRow` needs the result set's column types because fixed-width values
//! carry no length prefix. Row views are validated once when constructed, then
//! iterating them is infallible and allocation-free.

use core::iter::FusedIterator;

use ring_orm_db::{Error, Result};

use super::column::ColumnType;
use super::wire::Cursor;

/// A parsed text-protocol row.
///
/// Values are returned as raw bytes; SQL `NULL` is `None`, an empty value is
/// `Some(&[])`. The row has no embedded column count, so parsing consumes the
/// whole payload and counts its fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextRow<'a> {
    payload: &'a [u8],
    count: usize,
}

impl<'a> TextRow<'a> {
    /// Parses and validates a text-protocol row payload.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when a length-encoded field is truncated or
    /// truncated at its length prefix.
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(payload);
        let mut count = 0usize;
        while !cursor.rest().is_empty() {
            let Some((&marker, _)) = cursor.rest().split_first() else {
                break;
            };
            if marker == 0xFB {
                let _ = cursor.take(1, "text row NULL marker")?;
            } else {
                let _ = cursor.take_lenenc_bytes("text row value")?;
            }
            count = count
                .checked_add(1)
                .ok_or_else(|| Error::Protocol("text row column count overflows usize".into()))?;
        }
        Ok(Self { payload, count })
    }

    /// Number of columns in the row.
    pub fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` when the row has no columns.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Iterates over the column values in wire order.
    pub fn iter(&self) -> TextRowIter<'a> {
        TextRowIter {
            cursor: Cursor::new(self.payload),
            remaining: self.count,
        }
    }

    /// Returns the value at `index`.
    ///
    /// The outer `Option` is `None` when `index` is out of range; the inner
    /// `Option` is `None` for SQL `NULL`.
    pub fn get(&self, index: usize) -> Option<Option<&'a [u8]>> {
        self.iter().nth(index)
    }
}

/// Iterator over the values of a [`TextRow`].
#[derive(Debug, Clone, Copy)]
pub struct TextRowIter<'a> {
    cursor: Cursor<'a>,
    remaining: usize,
}

impl<'a> Iterator for TextRowIter<'a> {
    type Item = Option<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        let value = match self.cursor.rest().split_first() {
            Some((&0xFB, _)) => match self.cursor.take(1, "text row NULL marker") {
                Ok(_) => None,
                Err(_) => {
                    self.remaining = 0;
                    return None;
                }
            },
            Some(_) => match self.cursor.take_lenenc_bytes("text row value") {
                Ok(value) => Some(value),
                Err(_) => {
                    self.remaining = 0;
                    return None;
                }
            },
            None => {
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

impl ExactSizeIterator for TextRowIter<'_> {}
impl FusedIterator for TextRowIter<'_> {}

/// A parsed binary-protocol row.
///
/// `'a` is the lifetime of the row payload and `'t` the lifetime of the column
/// type slice. The constructor validates the whole row, so later iteration
/// cannot fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinaryRow<'a, 't> {
    bitmap: &'a [u8],
    values: &'a [u8],
    column_types: &'t [ColumnType],
}

impl<'a, 't> BinaryRow<'a, 't> {
    /// Parses and validates a binary-protocol row.
    ///
    /// `column_types` must be the result set's column types in wire order. It
    /// is used to determine each non-NULL value's width.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when the `0x00` row header is missing, the
    /// NULL bitmap or a value is truncated, trailing bytes remain, or a value
    /// uses an unsupported binary type.
    pub fn parse(payload: &'a [u8], column_types: &'t [ColumnType]) -> Result<Self> {
        let mut cursor = Cursor::new(payload);
        let header = cursor.take_u8("binary row header")?;
        if header != 0x00 {
            return Err(Error::Protocol(format!(
                "expected a binary row header (0x00), got {header:#04x}"
            )));
        }
        let bitmap_len = null_bitmap_len(column_types.len())?;
        let bitmap = cursor.take(bitmap_len, "binary row NULL bitmap")?;
        let values = cursor.rest();

        // Validate every value now so iteration later can stay infallible.
        let mut scan = Cursor::new(values);
        for (index, column_type) in column_types.iter().enumerate() {
            if is_null(bitmap, index)? {
                continue;
            }
            let _ = read_binary_value(&mut scan, *column_type)?;
        }
        scan.finish("binary row")?;

        Ok(Self {
            bitmap,
            values,
            column_types,
        })
    }

    /// Number of columns in the row.
    pub fn len(&self) -> usize {
        self.column_types.len()
    }

    /// Returns `true` when the row has no columns.
    pub fn is_empty(&self) -> bool {
        self.column_types.is_empty()
    }

    /// Iterates over the column values in wire order.
    pub fn iter(&self) -> BinaryRowIter<'a, 't> {
        BinaryRowIter {
            cursor: Cursor::new(self.values),
            bitmap: self.bitmap,
            column_types: self.column_types,
            index: 0,
        }
    }

    /// Returns the value at `index`.
    ///
    /// The outer `Option` is `None` when `index` is out of range; the inner
    /// `Option` is `None` for SQL `NULL`.
    pub fn get(&self, index: usize) -> Option<Option<&'a [u8]>> {
        self.iter().nth(index)
    }
}

/// Iterator over the values of a [`BinaryRow`].
#[derive(Debug, Clone, Copy)]
pub struct BinaryRowIter<'a, 't> {
    cursor: Cursor<'a>,
    bitmap: &'a [u8],
    column_types: &'t [ColumnType],
    index: usize,
}

impl<'a, 't> Iterator for BinaryRowIter<'a, 't> {
    type Item = Option<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        let column_type = *self.column_types.get(self.index)?;
        let index = self.index;
        let value = match is_null(self.bitmap, index) {
            Ok(true) => Some(None),
            Ok(false) => match read_binary_value(&mut self.cursor, column_type) {
                Ok(value) => Some(Some(value)),
                Err(_) => {
                    self.index = self.column_types.len();
                    return None;
                }
            },
            Err(_) => {
                self.index = self.column_types.len();
                return None;
            }
        };
        self.index = self.index.saturating_add(1);
        value
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.column_types.len().saturating_sub(self.index);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for BinaryRowIter<'_, '_> {}
impl FusedIterator for BinaryRowIter<'_, '_> {}

/// Returns the number of bytes in a binary row's NULL bitmap.
///
/// MySQL uses `(column_count + 7 + 2) / 8`, reserving the first two bits.
fn null_bitmap_len(columns: usize) -> Result<usize> {
    columns
        .checked_add(9)
        .map(|total| total / 8)
        .ok_or_else(|| Error::Protocol("binary row column count overflows usize".into()))
}

/// Returns whether column `index` is NULL in `bitmap`.
fn is_null(bitmap: &[u8], index: usize) -> Result<bool> {
    let bit = index
        .checked_add(2)
        .ok_or_else(|| Error::Protocol("binary row column index overflows usize".into()))?;
    let Some(byte) = bitmap.get(bit / 8) else {
        return Err(Error::Protocol(
            "binary row NULL bitmap is too short".into(),
        ));
    };
    Ok(byte & (1u8 << (bit % 8)) != 0)
}

/// Reads one binary-protocol value, returning its raw bytes.
///
/// Fixed-width numeric types consume their exact width; variable-width types
/// consume a length-encoded string. `TYPED_ARRAY` and unknown type codes are
/// rejected because their encoding is not implemented here.
fn read_binary_value<'a>(cursor: &mut Cursor<'a>, column_type: ColumnType) -> Result<&'a [u8]> {
    match column_type {
        ColumnType::Tiny => cursor.take(1, "binary row TINY value"),
        ColumnType::Short | ColumnType::Year => cursor.take(2, "binary row 16-bit value"),
        ColumnType::Long | ColumnType::Int24 | ColumnType::Float => {
            cursor.take(4, "binary row 32-bit value")
        }
        ColumnType::LongLong | ColumnType::Double => cursor.take(8, "binary row 64-bit value"),
        ColumnType::Decimal
        | ColumnType::Timestamp
        | ColumnType::Date
        | ColumnType::Time
        | ColumnType::DateTime
        | ColumnType::NewDate
        | ColumnType::VarChar
        | ColumnType::Bit
        | ColumnType::Timestamp2
        | ColumnType::DateTime2
        | ColumnType::Time2
        | ColumnType::Json
        | ColumnType::NewDecimal
        | ColumnType::Enum
        | ColumnType::Set
        | ColumnType::TinyBlob
        | ColumnType::MediumBlob
        | ColumnType::LongBlob
        | ColumnType::Blob
        | ColumnType::VarString
        | ColumnType::String
        | ColumnType::Geometry => cursor.take_lenenc_bytes("binary row variable value"),
        // A NULL-typed column carries no value bytes. Well-formed servers mark
        // it in the NULL bitmap; consuming nothing keeps the row aligned even
        // if a server omits the bit.
        ColumnType::Null => Ok(&[]),
        ColumnType::TypedArray => Err(Error::Protocol(
            "binary row TYPED_ARRAY values are not supported".into(),
        )),
        ColumnType::Other(code) => Err(Error::Protocol(format!(
            "unsupported binary row column type {code:#04x}"
        ))),
    }
}
