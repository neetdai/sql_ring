//! Diagnostic fields, copy responses, and protocol-version negotiation.
//!
//! These messages are validated once on decode and then exposed through
//! zero-copy iterators.

use core::iter::FusedIterator;

use ring_orm_db::{Error, Result};

use super::wire::{Cursor, FormatCode};

/// Structured fields of an `ErrorResponse` or `NoticeResponse`.
///
/// Each field is a one-byte code followed by a NUL-terminated string. The
/// list ends with a zero byte. Look up common fields with [`Self::get`] or
/// the convenience accessors; iterate with [`Self::iter`] to see every field
/// including unknown ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticFields<'a> {
    raw: &'a [u8],
}

impl<'a> DiagnosticFields<'a> {
    /// Code for the localized severity (`'S'`).
    pub const SEVERITY: u8 = b'S';
    /// Code for the non-localized severity (`'V'`).
    pub const SEVERITY_NON_LOCALIZED: u8 = b'V';
    /// Code for the SQLSTATE code (`'C'`).
    pub const SQLSTATE: u8 = b'C';
    /// Code for the primary message (`'M'`).
    pub const MESSAGE: u8 = b'M';
    /// Code for the detail message (`'D'`).
    pub const DETAIL: u8 = b'D';
    /// Code for the hint (`'H'`).
    pub const HINT: u8 = b'H';
    /// Code for the error position (`'P'`).
    pub const POSITION: u8 = b'P';
    /// Code for the internal query position (`'p'`).
    pub const INTERNAL_POSITION: u8 = b'p';
    /// Code for the internal query text (`'q'`).
    pub const INTERNAL_QUERY: u8 = b'q';
    /// Code for the context where the error occurred (`'W'`).
    pub const WHERE: u8 = b'W';
    /// Code for the schema name (`'s'`).
    pub const SCHEMA: u8 = b's';
    /// Code for the table name (`'t'`).
    pub const TABLE: u8 = b't';
    /// Code for the column name (`'c'`).
    pub const COLUMN: u8 = b'c';
    /// Code for the data type name (`'d'`).
    pub const DATA_TYPE: u8 = b'd';
    /// Code for the constraint name (`'n'`).
    pub const CONSTRAINT: u8 = b'n';
    /// Code for the server source file (`'F'`).
    pub const FILE: u8 = b'F';
    /// Code for the server source line (`'L'`).
    pub const LINE: u8 = b'L';
    /// Code for the server routine (`'R'`).
    pub const ROUTINE: u8 = b'R';

    pub(super) fn parse(body: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(body);
        loop {
            let code = cursor.take_u8("diagnostic field code")?;
            if code == 0 {
                break;
            }
            cursor.take_cstr("diagnostic field value")?;
        }
        cursor.finish("diagnostic response")?;
        Ok(Self { raw: body })
    }

    /// Iterates over every `(field code, UTF-8 value)` pair.
    pub fn iter(&self) -> DiagnosticFieldsIter<'a> {
        DiagnosticFieldsIter {
            cursor: Cursor::new(self.raw),
        }
    }

    /// Returns the first field with the given code, if present.
    pub fn get(&self, code: u8) -> Option<&'a str> {
        self.iter()
            .find_map(|(field_code, value)| (field_code == code).then_some(value))
    }

    /// Returns the localized severity, for example `"ERROR"`.
    pub fn severity(&self) -> Option<&'a str> {
        self.get(Self::SEVERITY)
    }

    /// Returns the SQLSTATE code, for example `"23505"`.
    pub fn sqlstate(&self) -> Option<&'a str> {
        self.get(Self::SQLSTATE)
    }

    /// Returns the primary human-readable message.
    pub fn message(&self) -> Option<&'a str> {
        self.get(Self::MESSAGE)
    }
}

/// Iterator over the `(code, value)` pairs of [`DiagnosticFields`].
#[derive(Debug, Clone, Copy)]
pub struct DiagnosticFieldsIter<'a> {
    cursor: Cursor<'a>,
}

impl<'a> Iterator for DiagnosticFieldsIter<'a> {
    type Item = (u8, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let code = self.cursor.take_u8("diagnostic field code").ok()?;
        if code == 0 {
            return None;
        }
        let value = self.cursor.take_cstr("diagnostic field value").ok()?;
        Some((code, value))
    }
}

impl FusedIterator for DiagnosticFieldsIter<'_> {}

/// The payload of a copy-start response (`CopyInResponse`,
/// `CopyOutResponse`, or `CopyBothResponse`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopyResponse<'a> {
    overall_format: FormatCode,
    column_formats: &'a [u8],
    column_count: u16,
}

impl<'a> CopyResponse<'a> {
    pub(super) fn parse(body: &'a [u8], message: &str) -> Result<Self> {
        let mut cursor = Cursor::new(body);
        let overall_format = FormatCode::from_wire_u8(cursor.take_u8(message)?)?;
        let column_count = cursor.take_u16(message)?;
        let format_bytes = usize::from(column_count).checked_mul(2).ok_or_else(|| {
            Error::Protocol(format!("{message} column format count overflows usize"))
        })?;
        let column_formats = cursor.take(format_bytes, message)?;
        cursor.finish(message)?;

        // Validate every per-column format code now.
        let mut scan = Cursor::new(column_formats);
        for _ in 0..column_count {
            FormatCode::from_wire_i16(scan.take_i16(message)?)?;
        }
        scan.finish(message)?;

        Ok(Self {
            overall_format,
            column_formats,
            column_count,
        })
    }

    /// Returns the overall format, or a column's format if the response
    /// overrides it (check [`Self::column_formats`] for each column).
    pub fn overall_format(&self) -> FormatCode {
        self.overall_format
    }

    /// Number of columns covered by this copy response.
    pub fn len(&self) -> usize {
        usize::from(self.column_count)
    }

    /// Returns `true` when no column format overrides are present.
    pub fn is_empty(&self) -> bool {
        self.column_count == 0
    }

    /// Iterates over the per-column format codes.
    pub fn column_formats(&self) -> CopyFormatIter<'a> {
        CopyFormatIter {
            cursor: Cursor::new(self.column_formats),
            remaining: self.column_count,
        }
    }
}

/// Iterator over the per-column format codes of a [`CopyResponse`].
#[derive(Debug, Clone, Copy)]
pub struct CopyFormatIter<'a> {
    cursor: Cursor<'a>,
    remaining: u16,
}

impl Iterator for CopyFormatIter<'_> {
    type Item = FormatCode;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        match self
            .cursor
            .take_i16("copy column format")
            .and_then(FormatCode::from_wire_i16)
        {
            Ok(format) => {
                self.remaining -= 1;
                Some(format)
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

impl ExactSizeIterator for CopyFormatIter<'_> {}
impl FusedIterator for CopyFormatIter<'_> {}

/// A parsed `NegotiateProtocolVersion` message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NegotiateProtocolVersion<'a> {
    newest_minor_version: i32,
    options: &'a [u8],
    option_count: usize,
}

impl<'a> NegotiateProtocolVersion<'a> {
    pub(super) fn parse(body: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(body);
        let newest_minor_version =
            cursor.take_i32("NegotiateProtocolVersion newest minor version")?;
        let count = cursor.take_i32("NegotiateProtocolVersion option count")?;
        let option_count = usize::try_from(count).map_err(|_| {
            Error::Protocol(format!(
                "negative NegotiateProtocolVersion option count {count}"
            ))
        })?;
        let options = cursor.rest();
        let mut scan = Cursor::new(options);
        for _ in 0..option_count {
            scan.take_cstr("NegotiateProtocolVersion option name")?;
        }
        scan.finish("NegotiateProtocolVersion")?;
        Ok(Self {
            newest_minor_version,
            options,
            option_count,
        })
    }

    /// The newest minor protocol version the server supports (protocol 3.x).
    pub fn newest_minor_version(&self) -> i32 {
        self.newest_minor_version
    }

    /// Number of protocol options the server did not recognize.
    pub fn unsupported_option_count(&self) -> usize {
        self.option_count
    }

    /// Iterates over the protocol option names the server did not recognize.
    pub fn unsupported_options(&self) -> NegotiateProtocolVersionOptionsIter<'a> {
        NegotiateProtocolVersionOptionsIter {
            cursor: Cursor::new(self.options),
            remaining: self.option_count,
        }
    }
}

/// Iterator over the unrecognized option names in a
/// [`NegotiateProtocolVersion`] message.
#[derive(Debug, Clone, Copy)]
pub struct NegotiateProtocolVersionOptionsIter<'a> {
    cursor: Cursor<'a>,
    remaining: usize,
}

impl<'a> Iterator for NegotiateProtocolVersionOptionsIter<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        match self
            .cursor
            .take_cstr("NegotiateProtocolVersion option name")
        {
            Ok(option) => {
                self.remaining -= 1;
                Some(option)
            }
            Err(_) => {
                self.remaining = 0;
                None
            }
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for NegotiateProtocolVersionOptionsIter<'_> {}
impl FusedIterator for NegotiateProtocolVersionOptionsIter<'_> {}
