//! Row descriptions, row values, and prepared-statement parameter shapes.
//!
//! All values borrow from the frame body. Every container validates its full
//! layout in `parse`, so accessors and iterators afterwards are infallible.

use core::iter::FusedIterator;

use ring_orm_db::{Error, Result};

use super::wire::{Cursor, FormatCode};

/// One column of a [`RowDescription`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldDescription<'a> {
    /// Column name.
    pub name: &'a str,
    /// OID of the source table, or `0` for a computed column.
    pub table_oid: u32,
    /// Attribute number of the source column, or `0` for a computed column.
    pub column_id: i16,
    /// OID of the column's data type.
    pub type_oid: u32,
    /// Type size in bytes; negative for variable-length types.
    pub type_size: i16,
    /// Type modifier; `-1` means no modifier.
    pub type_modifier: i32,
    /// Format of the values for this column in subsequent `DataRow` messages.
    pub format: FormatCode,
}

impl<'a> FieldDescription<'a> {
    pub(super) fn parse(cursor: &mut Cursor<'a>) -> Result<Self> {
        Ok(Self {
            name: cursor.take_cstr("RowDescription field name")?,
            table_oid: cursor.take_u32("RowDescription table OID")?,
            column_id: cursor.take_i16("RowDescription column attribute number")?,
            type_oid: cursor.take_u32("RowDescription type OID")?,
            type_size: cursor.take_i16("RowDescription type size")?,
            type_modifier: cursor.take_i32("RowDescription type modifier")?,
            format: FormatCode::from_wire_i16(cursor.take_i16("RowDescription format code")?)?,
        })
    }
}

/// A parsed `RowDescription` message: the column layout of a result set.
///
/// The layout is validated when this value is created; iterating it is
/// therefore infallible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowDescription<'a> {
    fields: &'a [u8],
    count: u16,
}

impl<'a> RowDescription<'a> {
    pub(super) fn parse(body: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(body);
        let count = cursor.take_u16("RowDescription field count")?;
        let fields = cursor.rest();
        let mut scan = Cursor::new(fields);
        for _ in 0..count {
            FieldDescription::parse(&mut scan)?;
        }
        scan.finish("RowDescription")?;
        Ok(Self { fields, count })
    }

    /// Number of columns described.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// Returns `true` when the description contains no columns.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Iterates over the column descriptions in wire order.
    pub fn iter(&self) -> RowDescriptionIter<'a> {
        RowDescriptionIter {
            cursor: Cursor::new(self.fields),
            remaining: self.count,
        }
    }
}

/// Iterator over the columns in a [`RowDescription`].
#[derive(Debug, Clone, Copy)]
pub struct RowDescriptionIter<'a> {
    cursor: Cursor<'a>,
    remaining: u16,
}

impl<'a> Iterator for RowDescriptionIter<'a> {
    type Item = FieldDescription<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        match FieldDescription::parse(&mut self.cursor) {
            Ok(field) => {
                self.remaining -= 1;
                Some(field)
            }
            // The buffer was validated by `RowDescription::parse`; this branch
            // is unreachable in practice, but ending the iterator is safer
            // than panicking.
            Err(_) => {
                self.remaining = 0;
                None
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = usize::from(self.remaining);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for RowDescriptionIter<'_> {}
impl FusedIterator for RowDescriptionIter<'_> {}

/// A parsed `DataRow` message: one row of result values.
///
/// Values are borrowed slices. SQL `NULL` is `None`; an empty value is
/// `Some(&[])`. The row layout is validated when this value is created, so
/// iteration and indexing cannot fail.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::{decode_backend_message, BackendMessage};
///
/// // DataRow with two columns: "a" and SQL NULL.
/// let wire = [
///     b'D', 0, 0, 0, 15, // tag and length
///     0, 2, // two columns
///     0, 0, 0, 1, b'a', // length 1, value "a"
///     0xFF, 0xFF, 0xFF, 0xFF, // length -1: NULL
/// ];
/// let (message, consumed) = decode_backend_message(&wire)?.expect("complete frame");
/// assert_eq!(consumed, wire.len());
/// assert!(matches!(message, BackendMessage::DataRow(_)));
/// if let BackendMessage::DataRow(row) = message {
///     assert_eq!(row.len(), 2);
///     assert_eq!(row.get(0), Some(Some(&b"a"[..])));
///     assert_eq!(row.get(1), Some(None));
///     assert_eq!(row.get(2), None);
/// }
/// # Ok::<(), ring_orm_postgresql::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DataRow<'a> {
    columns: &'a [u8],
    count: u16,
}

impl<'a> DataRow<'a> {
    pub(super) fn parse(body: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(body);
        let count = cursor.take_u16("DataRow column count")?;
        let columns = cursor.rest();

        // Validate every column now so iteration later stays infallible and
        // any malformed length is reported by the decoder.
        let mut scan = Cursor::new(columns);
        for _ in 0..count {
            let length = scan.take_i32("DataRow column length")?;
            if length == -1 {
                continue;
            }
            let length = usize::try_from(length)
                .map_err(|_| Error::Protocol(format!("negative DataRow column length {length}")))?;
            scan.take(length, "DataRow column value")?;
        }
        scan.finish("DataRow")?;

        Ok(Self { columns, count })
    }

    /// Number of columns in the row.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// Returns `true` when the row has no columns.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Iterates over the column values in wire order.
    pub fn iter(&self) -> DataRowIter<'a> {
        DataRowIter {
            cursor: Cursor::new(self.columns),
            remaining: self.count,
        }
    }

    /// Returns the value at `index`.
    ///
    /// The outer `Option` is `None` when `index` is out of range; the inner
    /// `Option` is `None` for SQL `NULL`. This scans from the start of the
    /// row, so iterating once is preferable when all columns are needed.
    pub fn get(&self, index: usize) -> Option<Option<&'a [u8]>> {
        self.iter().nth(index)
    }
}

/// Iterator over the values of a [`DataRow`].
#[derive(Debug, Clone, Copy)]
pub struct DataRowIter<'a> {
    cursor: Cursor<'a>,
    remaining: u16,
}

impl<'a> Iterator for DataRowIter<'a> {
    type Item = Option<&'a [u8]>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }

        let length = match self.cursor.take_i32("DataRow column length") {
            Ok(length) => length,
            Err(_) => {
                self.remaining = 0;
                return None;
            }
        };
        if length == -1 {
            self.remaining -= 1;
            return Some(None);
        }
        let Ok(length) = usize::try_from(length) else {
            self.remaining = 0;
            return None;
        };
        match self.cursor.take(length, "DataRow column value") {
            Ok(value) => {
                self.remaining -= 1;
                Some(Some(value))
            }
            Err(_) => {
                self.remaining = 0;
                None
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = usize::from(self.remaining);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for DataRowIter<'_> {}
impl FusedIterator for DataRowIter<'_> {}

/// A parsed `ParameterDescription` message: the parameter type OIDs of a
/// prepared statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterDescription<'a> {
    oids: &'a [u8],
    count: u16,
}

impl<'a> ParameterDescription<'a> {
    pub(super) fn parse(body: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(body);
        let count = cursor.take_u16("ParameterDescription parameter count")?;
        let oids = cursor.rest();
        let expected = usize::from(count).checked_mul(4).ok_or_else(|| {
            Error::Protocol("ParameterDescription parameter count overflows usize".into())
        })?;
        if oids.len() != expected {
            return Err(Error::Protocol(format!(
                "ParameterDescription expects {expected} bytes of OIDs but has {}",
                oids.len()
            )));
        }
        Ok(Self { oids, count })
    }

    /// Number of parameter OIDs.
    pub fn len(&self) -> usize {
        usize::from(self.count)
    }

    /// Returns `true` when the statement has no parameters.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Iterates over the parameter type OIDs.
    pub fn iter(&self) -> ParameterDescriptionIter<'a> {
        ParameterDescriptionIter {
            cursor: Cursor::new(self.oids),
            remaining: self.count,
        }
    }
}

/// Iterator over the parameter type OIDs in a [`ParameterDescription`].
#[derive(Debug, Clone, Copy)]
pub struct ParameterDescriptionIter<'a> {
    cursor: Cursor<'a>,
    remaining: u16,
}

impl Iterator for ParameterDescriptionIter<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        match self.cursor.take_u32("parameter type OID") {
            Ok(oid) => {
                self.remaining -= 1;
                Some(oid)
            }
            Err(_) => {
                self.remaining = 0;
                None
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = usize::from(self.remaining);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for ParameterDescriptionIter<'_> {}
impl FusedIterator for ParameterDescriptionIter<'_> {}
