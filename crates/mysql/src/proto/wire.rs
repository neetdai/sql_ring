//! Wire primitives shared by the MySQL protocol decoders and encoders.
//!
//! MySQL uses little-endian integers, length-encoded integers/strings, and
//! NUL-terminated strings depending on the context. Strings are treated as
//! UTF-8: ring-orm connects with a UTF-8 character set (for example utf8mb4),
//! and a non-UTF-8 string is reported as a protocol error rather than being
//! silently replaced.
//!
//! This module performs no I/O and allocates nothing while decoding.

use ring_orm_db::{Error, Result};

/// The largest payload a single MySQL packet can carry (`24`-bit length).
///
/// A payload of exactly this length signals that a continuation packet
/// follows. [`encode_packet`](super::encode_packet) therefore only emits
/// single-packet messages smaller than this value; callers that need larger
/// messages must split them at this boundary and advance the sequence id.
pub const MAX_PACKET_PAYLOAD: usize = 0x00FF_FFFF;

/// Capability flags exchanged in the handshake (`CLIENT_*`).
///
/// The constants keep MySQL's wire names but drop the `CLIENT_` prefix because
/// the module name already carries it, for example
/// `capability::PROTOCOL_41`.
pub mod capability {
    /// `CLIENT_LONG_PASSWORD` (`0x0000_0001`).
    pub const LONG_PASSWORD: u32 = 0x0000_0001;
    /// `CLIENT_FOUND_ROWS` (`0x0000_0002`).
    pub const FOUND_ROWS: u32 = 0x0000_0002;
    /// `CLIENT_LONG_FLAG` (`0x0000_0004`).
    pub const LONG_FLAG: u32 = 0x0000_0004;
    /// `CLIENT_CONNECT_WITH_DB` (`0x0000_0008`): the handshake response carries
    /// a default database.
    pub const CONNECT_WITH_DB: u32 = 0x0000_0008;
    /// `CLIENT_NO_SCHEMA` (`0x0000_0010`).
    pub const NO_SCHEMA: u32 = 0x0000_0010;
    /// `CLIENT_COMPRESS` (`0x0000_0020`): compressed protocol.
    pub const COMPRESS: u32 = 0x0000_0020;
    /// `CLIENT_ODBC` (`0x0000_0040`).
    pub const ODBC: u32 = 0x0000_0040;
    /// `CLIENT_LOCAL_FILES` (`0x0000_0080`): server may request local files.
    pub const LOCAL_FILES: u32 = 0x0000_0080;
    /// `CLIENT_IGNORE_SPACE` (`0x0000_0100`).
    pub const IGNORE_SPACE: u32 = 0x0000_0100;
    /// `CLIENT_PROTOCOL_41` (`0x0000_0200`): the 4.1 protocol format.
    pub const PROTOCOL_41: u32 = 0x0000_0200;
    /// `CLIENT_INTERACTIVE` (`0x0000_0400`).
    pub const INTERACTIVE: u32 = 0x0000_0400;
    /// `CLIENT_SSL` (`0x0000_0800`): the connection starts with an SSL request.
    pub const SSL: u32 = 0x0000_0800;
    /// `CLIENT_IGNORE_SIGPIPE` (`0x0000_1000`).
    pub const IGNORE_SIGPIPE: u32 = 0x0000_1000;
    /// `CLIENT_TRANSACTIONS` (`0x0000_2000`): server reports transaction state.
    pub const TRANSACTIONS: u32 = 0x0000_2000;
    /// `CLIENT_RESERVED` (`0x0000_4000`).
    pub const RESERVED: u32 = 0x0000_4000;
    /// `CLIENT_SECURE_CONNECTION` (`0x0000_8000`): auth response is
    /// length-prefixed by one byte.
    pub const SECURE_CONNECTION: u32 = 0x0000_8000;
    /// `CLIENT_MULTI_STATEMENTS` (`0x0001_0000`).
    pub const MULTI_STATEMENTS: u32 = 0x0001_0000;
    /// `CLIENT_MULTI_RESULTS` (`0x0002_0000`).
    pub const MULTI_RESULTS: u32 = 0x0002_0000;
    /// `CLIENT_PS_MULTI_RESULTS` (`0x0004_0000`).
    pub const PS_MULTI_RESULTS: u32 = 0x0004_0000;
    /// `CLIENT_PLUGIN_AUTH` (`0x0008_0000`): handshake carries an auth plugin
    /// name.
    pub const PLUGIN_AUTH: u32 = 0x0008_0000;
    /// `CLIENT_CONNECT_ATTRS` (`0x0010_0000`): handshake carries key/value
    /// connection attributes.
    pub const CONNECT_ATTRS: u32 = 0x0010_0000;
    /// `CLIENT_PLUGIN_AUTH_LENENC_CLIENT_DATA` (`0x0020_0000`): auth response
    /// is a length-encoded string.
    pub const PLUGIN_AUTH_LENENC_CLIENT_DATA: u32 = 0x0020_0000;
    /// `CLIENT_CAN_HANDLE_EXPIRED_PASSWORDS` (`0x0040_0000`).
    pub const CAN_HANDLE_EXPIRED_PASSWORDS: u32 = 0x0040_0000;
    /// `CLIENT_SESSION_TRACK` (`0x0080_0000`): OK packets carry session state.
    pub const SESSION_TRACK: u32 = 0x0080_0000;
    /// `CLIENT_DEPRECATE_EOF` (`0x0100_0000`): OK packets terminate result sets
    /// instead of EOF packets.
    pub const DEPRECATE_EOF: u32 = 0x0100_0000;
    /// `CLIENT_OPTIONAL_RESULTSET_METADATA` (`0x0200_0000`).
    pub const OPTIONAL_RESULTSET_METADATA: u32 = 0x0200_0000;
    /// `CLIENT_ZSTD_COMPRESSION_ALGORITHM` (`0x0400_0000`).
    pub const ZSTD_COMPRESSION_ALGORITHM: u32 = 0x0400_0000;
    /// `CLIENT_QUERY_ATTRIBUTES` (`0x0800_0000`): query commands carry
    /// attributes before their parameters.
    pub const QUERY_ATTRIBUTES: u32 = 0x0800_0000;
    /// `CLIENT_MULTI_FACTOR_AUTHENTICATION` (`0x1000_0000`).
    pub const MULTI_FACTOR_AUTHENTICATION: u32 = 0x1000_0000;
    /// `CLIENT_CAPABILITY_EXTENSION` (`0x2000_0000`).
    pub const CAPABILITY_EXTENSION: u32 = 0x2000_0000;
    /// `CLIENT_SSL_VERIFY_SERVER_CERT` (`0x4000_0000`).
    pub const SSL_VERIFY_SERVER_CERT: u32 = 0x4000_0000;
    /// `CLIENT_REMEMBER_OPTIONS` (`0x8000_0000`).
    pub const REMEMBER_OPTIONS: u32 = 0x8000_0000;
}

/// Server status flags carried by OK and EOF packets (`SERVER_STATUS_*`).
///
/// The constants keep MySQL's wire names but drop the `SERVER_STATUS_`
/// prefix.
pub mod status {
    /// `SERVER_STATUS_IN_TRANS` (`0x0001`): a transaction is in progress.
    pub const IN_TRANS: u16 = 0x0001;
    /// `SERVER_STATUS_AUTOCOMMIT` (`0x0002`).
    pub const AUTOCOMMIT: u16 = 0x0002;
    /// `SERVER_MORE_RESULTS_EXISTS` (`0x0008`).
    pub const MORE_RESULTS_EXISTS: u16 = 0x0008;
    /// `SERVER_STATUS_NO_GOOD_INDEX_USED` (`0x0010`).
    pub const NO_GOOD_INDEX_USED: u16 = 0x0010;
    /// `SERVER_STATUS_NO_INDEX_USED` (`0x0020`).
    pub const NO_INDEX_USED: u16 = 0x0020;
    /// `SERVER_STATUS_CURSOR_EXISTS` (`0x0040`).
    pub const CURSOR_EXISTS: u16 = 0x0040;
    /// `SERVER_STATUS_LAST_ROW_SENT` (`0x0080`).
    pub const LAST_ROW_SENT: u16 = 0x0080;
    /// `SERVER_STATUS_DB_DROPPED` (`0x0100`).
    pub const DB_DROPPED: u16 = 0x0100;
    /// `SERVER_STATUS_NO_BACKSLASH_ESCAPES` (`0x0200`).
    pub const NO_BACKSLASH_ESCAPES: u16 = 0x0200;
    /// `SERVER_STATUS_METADATA_CHANGED` (`0x0400`).
    pub const METADATA_CHANGED: u16 = 0x0400;
    /// `SERVER_QUERY_WAS_SLOW` (`0x0800`).
    pub const QUERY_WAS_SLOW: u16 = 0x0800;
    /// `SERVER_PS_OUT_PARAMS` (`0x1000`).
    pub const PS_OUT_PARAMS: u16 = 0x1000;
    /// `SERVER_STATUS_IN_TRANS_READONLY` (`0x2000`).
    pub const IN_TRANS_READONLY: u16 = 0x2000;
    /// `SERVER_SESSION_STATE_CHANGED` (`0x4000`).
    pub const SESSION_STATE_CHANGED: u16 = 0x4000;
}

/// A bounds-checked cursor over a borrowed wire buffer.
///
/// `Cursor` never allocates and never panics: every failure is an
/// [`Error::Protocol`]. It is crate-private because callers see typed protocol
/// values instead.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Cursor<'a> {
    bytes: &'a [u8],
}

impl<'a> Cursor<'a> {
    /// Wraps `bytes` without copying or validating anything yet.
    pub(crate) const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// Returns the bytes that have not been consumed yet.
    pub(crate) const fn rest(&self) -> &'a [u8] {
        self.bytes
    }

    /// Consumes exactly `len` bytes.
    pub(crate) fn take(&mut self, len: usize, what: &str) -> Result<&'a [u8]> {
        let Some((head, tail)) = self.bytes.split_at_checked(len) else {
            return Err(Error::Protocol(format!(
                "truncated {what}: expected {len} byte(s), only {} available",
                self.bytes.len()
            )));
        };
        self.bytes = tail;
        Ok(head)
    }

    /// Consumes one byte.
    pub(crate) fn take_u8(&mut self, what: &str) -> Result<u8> {
        let Some((&byte, tail)) = self.bytes.split_first() else {
            return Err(Error::Protocol(format!("truncated {what}")));
        };
        self.bytes = tail;
        Ok(byte)
    }

    /// Consumes a little-endian unsigned 16-bit integer.
    pub(crate) fn take_u16_le(&mut self, what: &str) -> Result<u16> {
        let bytes = self.take(2, what)?;
        let Ok(array) = <[u8; 2]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid u16 encoding for {what}")));
        };
        Ok(u16::from_le_bytes(array))
    }

    /// Consumes a little-endian unsigned 24-bit integer.
    pub(crate) fn take_u24_le(&mut self, what: &str) -> Result<u32> {
        let bytes = self.take(3, what)?;
        let Ok([b0, b1, b2]) = <[u8; 3]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid u24 encoding for {what}")));
        };
        Ok(u32::from_le_bytes([b0, b1, b2, 0]))
    }

    /// Consumes a little-endian unsigned 32-bit integer.
    pub(crate) fn take_u32_le(&mut self, what: &str) -> Result<u32> {
        let bytes = self.take(4, what)?;
        let Ok(array) = <[u8; 4]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid u32 encoding for {what}")));
        };
        Ok(u32::from_le_bytes(array))
    }

    /// Consumes a little-endian unsigned 64-bit integer.
    pub(crate) fn take_u64_le(&mut self, what: &str) -> Result<u64> {
        let bytes = self.take(8, what)?;
        let Ok(array) = <[u8; 8]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid u64 encoding for {what}")));
        };
        Ok(u64::from_le_bytes(array))
    }

    /// Consumes a NUL-terminated UTF-8 string.
    ///
    /// The returned slice borrows directly from the input buffer.
    pub(crate) fn take_cstr(&mut self, what: &str) -> Result<&'a str> {
        let Some(nul) = self.bytes.iter().position(|&byte| byte == 0) else {
            return Err(Error::Protocol(format!("unterminated string in {what}")));
        };
        let (raw, rest) = self.bytes.split_at(nul);
        let Some(tail) = rest.get(1..) else {
            return Err(Error::Protocol(format!(
                "missing string terminator in {what}"
            )));
        };
        self.bytes = tail;
        std::str::from_utf8(raw)
            .map_err(|error| Error::Protocol(format!("non-UTF-8 string in {what}: {error}")))
    }

    /// Consumes a length-encoded integer.
    ///
    /// `0xFB` is the row-NULL marker rather than an integer; callers that decode
    /// rows handle it before calling this method.
    pub(crate) fn take_lenenc_int(&mut self, what: &str) -> Result<u64> {
        let marker = self.take_u8(what)?;
        match marker {
            0..=0xFA => Ok(u64::from(marker)),
            0xFB => Err(Error::Protocol(format!(
                "{what}: NULL marker encountered where a length-encoded integer was expected"
            ))),
            0xFC => Ok(u64::from(self.take_u16_le(what)?)),
            0xFD => Ok(u64::from(self.take_u24_le(what)?)),
            0xFE => self.take_u64_le(what),
            0xFF => Err(Error::Protocol(format!(
                "{what}: invalid length-encoded integer marker 0xff"
            ))),
        }
    }

    /// Consumes a length-encoded byte string.
    pub(crate) fn take_lenenc_bytes(&mut self, what: &str) -> Result<&'a [u8]> {
        let len = self.take_lenenc_int(what)?;
        let len = usize::try_from(len)
            .map_err(|_| Error::Protocol(format!("{what} length {len} does not fit in usize")))?;
        self.take(len, what)
    }

    /// Consumes a length-encoded UTF-8 string.
    pub(crate) fn take_lenenc_str(&mut self, what: &str) -> Result<&'a str> {
        let bytes = self.take_lenenc_bytes(what)?;
        std::str::from_utf8(bytes)
            .map_err(|error| Error::Protocol(format!("non-UTF-8 string in {what}: {error}")))
    }

    /// Fails when any byte remains, naming the value in the error.
    pub(crate) fn finish(self, what: &str) -> Result<()> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(Error::Protocol(format!(
                "{what} has {} unexpected trailing byte(s)",
                self.bytes.len()
            )))
        }
    }
}

/// Appends a length-encoded integer to `buf`.
///
/// This is crate-private because the public encoders write complete packets;
/// only the handshake response needs to emit its auth response in this format.
pub(crate) fn write_lenenc_int(buf: &mut Vec<u8>, value: u64) -> Result<()> {
    if value <= 0xFA {
        let byte = u8::try_from(value).map_err(|_| {
            Error::Protocol(format!("length-encoded integer {value} does not fit in u8"))
        })?;
        buf.push(byte);
        return Ok(());
    }
    if value <= u64::from(u16::MAX) {
        let value = u16::try_from(value).map_err(|_| {
            Error::Protocol(format!(
                "length-encoded integer {value} does not fit in u16"
            ))
        })?;
        buf.push(0xFC);
        buf.extend_from_slice(&value.to_le_bytes());
        return Ok(());
    }
    if value <= 0x00FF_FFFF {
        let value = u32::try_from(value).map_err(|_| {
            Error::Protocol(format!(
                "length-encoded integer {value} does not fit in u24"
            ))
        })?;
        let [b0, b1, b2, _] = value.to_le_bytes();
        buf.push(0xFD);
        buf.extend_from_slice(&[b0, b1, b2]);
        return Ok(());
    }
    buf.push(0xFE);
    buf.extend_from_slice(&value.to_le_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenenc_round_trips_boundary_values() {
        for value in [
            0,
            1,
            0xFA,
            0xFB,
            u64::from(u16::MAX),
            0x1_0000,
            0x00FF_FFFF,
            0x0100_0000,
            u64::MAX,
        ] {
            let mut wire = Vec::new();
            write_lenenc_int(&mut wire, value).unwrap();

            let mut cursor = Cursor::new(&wire);
            assert_eq!(cursor.take_lenenc_int("test value").unwrap(), value);
            cursor.finish("test value").unwrap();
        }
    }

    #[test]
    fn lenenc_rejects_null_and_invalid_markers() {
        let mut cursor = Cursor::new(&[0xFB]);
        assert!(cursor.take_lenenc_int("test value").is_err());

        let mut cursor = Cursor::new(&[0xFF]);
        assert!(cursor.take_lenenc_int("test value").is_err());
    }

    #[test]
    fn lenenc_bytes_report_truncation() {
        // Length 5, but only two value bytes follow.
        let mut cursor = Cursor::new(&[5, b'a', b'b']);
        assert!(cursor.take_lenenc_bytes("test value").is_err());
    }

    #[test]
    fn cstr_rejects_missing_terminator_and_non_utf8() {
        let mut cursor = Cursor::new(b"unterminated");
        assert!(cursor.take_cstr("test string").is_err());

        let mut cursor = Cursor::new(&[0xFF, 0x00]);
        assert!(cursor.take_cstr("test string").is_err());
    }
}
