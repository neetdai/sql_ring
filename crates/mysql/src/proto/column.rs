//! Column metadata: wire type codes and `ColumnDefinition41`.
//!
//! A `ColumnDefinition41` packet describes one column of a result set or one
//! parameter of a prepared statement. Every string field borrows from the
//! packet payload, so decoding allocates nothing.

use ring_orm_db::{Error, Result};

use super::wire::Cursor;

/// MySQL's `enum_field_types` wire type code.
///
/// The protocol reserves a single byte for the type. Codes this version does
/// not know are preserved as [`ColumnType::Other`] so metadata can still be
/// inspected; binary-row decoding rejects them because their value width is
/// unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnType {
    /// `MYSQL_TYPE_DECIMAL` (`0x00`).
    Decimal,
    /// `MYSQL_TYPE_TINY` (`0x01`).
    Tiny,
    /// `MYSQL_TYPE_SHORT` (`0x02`).
    Short,
    /// `MYSQL_TYPE_LONG` (`0x03`).
    Long,
    /// `MYSQL_TYPE_FLOAT` (`0x04`).
    Float,
    /// `MYSQL_TYPE_DOUBLE` (`0x05`).
    Double,
    /// `MYSQL_TYPE_NULL` (`0x06`).
    Null,
    /// `MYSQL_TYPE_TIMESTAMP` (`0x07`).
    Timestamp,
    /// `MYSQL_TYPE_LONGLONG` (`0x08`).
    LongLong,
    /// `MYSQL_TYPE_INT24` (`0x09`).
    Int24,
    /// `MYSQL_TYPE_DATE` (`0x0A`).
    Date,
    /// `MYSQL_TYPE_TIME` (`0x0B`).
    Time,
    /// `MYSQL_TYPE_DATETIME` (`0x0C`).
    DateTime,
    /// `MYSQL_TYPE_YEAR` (`0x0D`).
    Year,
    /// `MYSQL_TYPE_NEWDATE` (`0x0E`).
    NewDate,
    /// `MYSQL_TYPE_VARCHAR` (`0x0F`).
    VarChar,
    /// `MYSQL_TYPE_BIT` (`0x10`).
    Bit,
    /// `MYSQL_TYPE_TIMESTAMP2` (`0x11`).
    Timestamp2,
    /// `MYSQL_TYPE_DATETIME2` (`0x12`).
    DateTime2,
    /// `MYSQL_TYPE_TIME2` (`0x13`).
    Time2,
    /// `MYSQL_TYPE_TYPED_ARRAY` (`0x14`).
    TypedArray,
    /// `MYSQL_TYPE_JSON` (`0xF5`).
    Json,
    /// `MYSQL_TYPE_NEWDECIMAL` (`0xF6`).
    NewDecimal,
    /// `MYSQL_TYPE_ENUM` (`0xF7`).
    Enum,
    /// `MYSQL_TYPE_SET` (`0xF8`).
    Set,
    /// `MYSQL_TYPE_TINY_BLOB` (`0xF9`).
    TinyBlob,
    /// `MYSQL_TYPE_MEDIUM_BLOB` (`0xFA`).
    MediumBlob,
    /// `MYSQL_TYPE_LONG_BLOB` (`0xFB`).
    LongBlob,
    /// `MYSQL_TYPE_BLOB` (`0xFC`).
    Blob,
    /// `MYSQL_TYPE_VAR_STRING` (`0xFD`).
    VarString,
    /// `MYSQL_TYPE_STRING` (`0xFE`).
    String,
    /// `MYSQL_TYPE_GEOMETRY` (`0xFF`).
    Geometry,
    /// A type code this version does not know.
    Other(u8),
}

impl ColumnType {
    /// Decodes a wire type byte, preserving unknown codes as
    /// [`ColumnType::Other`].
    pub const fn from_wire(code: u8) -> Self {
        match code {
            0x00 => Self::Decimal,
            0x01 => Self::Tiny,
            0x02 => Self::Short,
            0x03 => Self::Long,
            0x04 => Self::Float,
            0x05 => Self::Double,
            0x06 => Self::Null,
            0x07 => Self::Timestamp,
            0x08 => Self::LongLong,
            0x09 => Self::Int24,
            0x0A => Self::Date,
            0x0B => Self::Time,
            0x0C => Self::DateTime,
            0x0D => Self::Year,
            0x0E => Self::NewDate,
            0x0F => Self::VarChar,
            0x10 => Self::Bit,
            0x11 => Self::Timestamp2,
            0x12 => Self::DateTime2,
            0x13 => Self::Time2,
            0x14 => Self::TypedArray,
            0xF5 => Self::Json,
            0xF6 => Self::NewDecimal,
            0xF7 => Self::Enum,
            0xF8 => Self::Set,
            0xF9 => Self::TinyBlob,
            0xFA => Self::MediumBlob,
            0xFB => Self::LongBlob,
            0xFC => Self::Blob,
            0xFD => Self::VarString,
            0xFE => Self::String,
            0xFF => Self::Geometry,
            other => Self::Other(other),
        }
    }

    /// Returns this type's wire byte.
    pub const fn to_wire(self) -> u8 {
        match self {
            Self::Decimal => 0x00,
            Self::Tiny => 0x01,
            Self::Short => 0x02,
            Self::Long => 0x03,
            Self::Float => 0x04,
            Self::Double => 0x05,
            Self::Null => 0x06,
            Self::Timestamp => 0x07,
            Self::LongLong => 0x08,
            Self::Int24 => 0x09,
            Self::Date => 0x0A,
            Self::Time => 0x0B,
            Self::DateTime => 0x0C,
            Self::Year => 0x0D,
            Self::NewDate => 0x0E,
            Self::VarChar => 0x0F,
            Self::Bit => 0x10,
            Self::Timestamp2 => 0x11,
            Self::DateTime2 => 0x12,
            Self::Time2 => 0x13,
            Self::TypedArray => 0x14,
            Self::Json => 0xF5,
            Self::NewDecimal => 0xF6,
            Self::Enum => 0xF7,
            Self::Set => 0xF8,
            Self::TinyBlob => 0xF9,
            Self::MediumBlob => 0xFA,
            Self::LongBlob => 0xFB,
            Self::Blob => 0xFC,
            Self::VarString => 0xFD,
            Self::String => 0xFE,
            Self::Geometry => 0xFF,
            Self::Other(code) => code,
        }
    }
}

/// Column flag bits from `ColumnDefinition41` (`*_FLAG`).
///
/// The constants keep MySQL's wire names but drop the `_FLAG` suffix.
pub mod column_flags {
    /// `NOT_NULL_FLAG` (`0x0001`).
    pub const NOT_NULL: u16 = 0x0001;
    /// `PRI_KEY_FLAG` (`0x0002`).
    pub const PRI_KEY: u16 = 0x0002;
    /// `UNIQUE_KEY_FLAG` (`0x0004`).
    pub const UNIQUE_KEY: u16 = 0x0004;
    /// `MULTIPLE_KEY_FLAG` (`0x0008`).
    pub const MULTIPLE_KEY: u16 = 0x0008;
    /// `BLOB_FLAG` (`0x0010`).
    pub const BLOB: u16 = 0x0010;
    /// `UNSIGNED_FLAG` (`0x0020`).
    pub const UNSIGNED: u16 = 0x0020;
    /// `ZEROFILL_FLAG` (`0x0040`).
    pub const ZEROFILL: u16 = 0x0040;
    /// `BINARY_FLAG` (`0x0080`).
    pub const BINARY: u16 = 0x0080;
    /// `ENUM_FLAG` (`0x0100`).
    pub const ENUM: u16 = 0x0100;
    /// `AUTO_INCREMENT_FLAG` (`0x0200`).
    pub const AUTO_INCREMENT: u16 = 0x0200;
    /// `TIMESTAMP_FLAG` (`0x0400`).
    pub const TIMESTAMP: u16 = 0x0400;
    /// `SET_FLAG` (`0x0800`).
    pub const SET: u16 = 0x0800;
    /// `NO_DEFAULT_VALUE_FLAG` (`0x1000`).
    pub const NO_DEFAULT_VALUE: u16 = 0x1000;
    /// `ON_UPDATE_NOW_FLAG` (`0x2000`).
    pub const ON_UPDATE_NOW: u16 = 0x2000;
    /// `PART_KEY_FLAG` (`0x4000`).
    pub const PART_KEY: u16 = 0x4000;
    /// `NUM_FLAG` (`0x8000`).
    pub const NUM: u16 = 0x8000;
}

/// A parsed `ColumnDefinition41` packet.
///
/// The six name fields borrow from the packet payload. `column_type` is the
/// wire type of the values this column/parameter carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnDefinition<'a> {
    /// Catalog name; MySQL sends `"def"`.
    pub catalog: &'a str,
    /// Schema (database) name.
    pub schema: &'a str,
    /// Table alias.
    pub table: &'a str,
    /// Original table name.
    pub org_table: &'a str,
    /// Column or parameter name.
    pub name: &'a str,
    /// Original column name.
    pub org_name: &'a str,
    /// Character set/collation id of the column.
    pub character_set: u16,
    /// Maximum display width, in bytes.
    pub column_length: u32,
    /// Wire type of the column's values.
    pub column_type: ColumnType,
    /// Column flags; see [`column_flags`].
    pub flags: u16,
    /// Number of decimals for numeric columns, otherwise `0`.
    pub decimals: u8,
}

impl<'a> ColumnDefinition<'a> {
    /// Parses a `ColumnDefinition41` packet payload (without the packet
    /// header).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when a length is truncated, a string is not
    /// UTF-8, the fixed-length marker is not `0x0c`, or trailing bytes remain.
    ///
    /// # Examples
    ///
    /// ```
    /// use ring_orm_mysql::proto::{ColumnDefinition, ColumnType};
    ///
    /// let mut body = Vec::new();
    /// for field in ["def", "app", "users", "users", "id", "id"] {
    ///     body.push(u8::try_from(field.len()).expect("short field"));
    ///     body.extend_from_slice(field.as_bytes());
    /// }
    /// body.push(0x0c);
    /// body.extend_from_slice(&33u16.to_le_bytes());
    /// body.extend_from_slice(&11u32.to_le_bytes());
    /// body.push(ColumnType::Long.to_wire());
    /// body.extend_from_slice(&0u16.to_le_bytes());
    /// body.push(0);
    /// body.extend_from_slice(&[0, 0]);
    ///
    /// let column = ColumnDefinition::parse(&body)?;
    /// assert_eq!(column.name, "id");
    /// assert_eq!(column.column_type, ColumnType::Long);
    /// # Ok::<(), ring_orm_mysql::Error>(())
    /// ```
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(payload);
        let catalog = cursor.take_lenenc_str("column definition catalog")?;
        let schema = cursor.take_lenenc_str("column definition schema")?;
        let table = cursor.take_lenenc_str("column definition table")?;
        let org_table = cursor.take_lenenc_str("column definition original table")?;
        let name = cursor.take_lenenc_str("column definition name")?;
        let org_name = cursor.take_lenenc_str("column definition original name")?;

        let fixed_length = cursor.take_u8("column definition fixed-length marker")?;
        if fixed_length != 0x0C {
            return Err(Error::Protocol(format!(
                "unsupported column definition fixed-length marker {fixed_length:#04x}; expected 0x0c"
            )));
        }

        let character_set = cursor.take_u16_le("column definition character set")?;
        let column_length = cursor.take_u32_le("column definition length")?;
        let column_type = ColumnType::from_wire(cursor.take_u8("column definition type")?);
        let flags = cursor.take_u16_le("column definition flags")?;
        let decimals = cursor.take_u8("column definition decimals")?;
        let filler = cursor.take(2, "column definition filler")?;
        if filler.iter().any(|&byte| byte != 0) {
            return Err(Error::Protocol(
                "column definition filler must be two zero bytes".into(),
            ));
        }
        cursor.finish("ColumnDefinition41")?;

        Ok(Self {
            catalog,
            schema,
            table,
            org_table,
            name,
            org_name,
            character_set,
            column_length,
            column_type,
            flags,
            decimals,
        })
    }

    /// Returns `true` when the column is unsigned.
    pub fn is_unsigned(&self) -> bool {
        self.flags & column_flags::UNSIGNED != 0
    }

    /// Returns `true` when the column has the binary flag set.
    pub fn is_binary(&self) -> bool {
        self.flags & column_flags::BINARY != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_type_codes_round_trip() {
        for code in [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0x0C, 0x0D,
            0x0E, 0x0F, 0x10, 0x11, 0x12, 0x13, 0x14, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0xFB,
            0xFC, 0xFD, 0xFE, 0xFF,
        ] {
            assert_eq!(ColumnType::from_wire(code).to_wire(), code);
        }
        assert_eq!(ColumnType::from_wire(0x42), ColumnType::Other(0x42));
        assert_eq!(ColumnType::Other(0x42).to_wire(), 0x42);
    }
}
