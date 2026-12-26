//! Wire primitives shared by the PostgreSQL protocol encoder and decoder.
//!
//! This is the lowest layer of [`super`]: byte order, length-prefixed strings,
//! message type bytes, and small wire enums. It performs no I/O and does not
//! allocate on the success path.
//!
//! Strings on the wire are treated as UTF-8. ring-orm connects with
//! `client_encoding = UTF8`; a non-UTF-8 string is reported as a protocol
//! error rather than being silently replaced.

use ring_orm_db::Error;

/// The PostgreSQL protocol version 3.0 (`196608`, or `0x0003_0000`).
pub const PROTOCOL_VERSION_3_0: i32 = 196_608;

/// The request code carried by an `SSLRequest` packet.
pub const SSL_REQUEST_CODE: i32 = 80_877_103;

/// The request code carried by a `CancelRequest` packet.
pub const CANCEL_REQUEST_CODE: i32 = 80_877_102;

/// Message type bytes used by the PostgreSQL v3 wire protocol.
///
/// The two directions use different tag namespaces: for example, backend
/// `CommandComplete` is `'C'` while frontend `Close` is also `'C'`.
pub mod tag {
    /// Backend (server to client) message type bytes.
    pub mod backend {
        /// `Authentication` (`'R'`).
        pub const AUTHENTICATION: u8 = b'R';
        /// `BackendKeyData` (`'K'`).
        pub const BACKEND_KEY_DATA: u8 = b'K';
        /// `BindComplete` (`'2'`).
        pub const BIND_COMPLETE: u8 = b'2';
        /// `CloseComplete` (`'3'`).
        pub const CLOSE_COMPLETE: u8 = b'3';
        /// `CommandComplete` (`'C'`).
        pub const COMMAND_COMPLETE: u8 = b'C';
        /// `CopyData` (`'d'`).
        pub const COPY_DATA: u8 = b'd';
        /// `CopyDone` (`'c'`).
        pub const COPY_DONE: u8 = b'c';
        /// `CopyInResponse` (`'G'`).
        pub const COPY_IN_RESPONSE: u8 = b'G';
        /// `CopyOutResponse` (`'H'`).
        pub const COPY_OUT_RESPONSE: u8 = b'H';
        /// `CopyBothResponse` (`'W'`).
        pub const COPY_BOTH_RESPONSE: u8 = b'W';
        /// `DataRow` (`'D'`).
        pub const DATA_ROW: u8 = b'D';
        /// `EmptyQueryResponse` (`'I'`).
        pub const EMPTY_QUERY_RESPONSE: u8 = b'I';
        /// `ErrorResponse` (`'E'`).
        pub const ERROR_RESPONSE: u8 = b'E';
        /// `FunctionCallResponse` (`'V'`).
        pub const FUNCTION_CALL_RESPONSE: u8 = b'V';
        /// `NegotiateProtocolVersion` (`'v'`).
        pub const NEGOTIATE_PROTOCOL_VERSION: u8 = b'v';
        /// `NoData` (`'n'`).
        pub const NO_DATA: u8 = b'n';
        /// `NoticeResponse` (`'N'`).
        pub const NOTICE_RESPONSE: u8 = b'N';
        /// `NotificationResponse` (`'A'`).
        pub const NOTIFICATION_RESPONSE: u8 = b'A';
        /// `ParameterDescription` (`'t'`).
        pub const PARAMETER_DESCRIPTION: u8 = b't';
        /// `ParameterStatus` (`'S'`).
        pub const PARAMETER_STATUS: u8 = b'S';
        /// `ParseComplete` (`'1'`).
        pub const PARSE_COMPLETE: u8 = b'1';
        /// `PortalSuspended` (`'s'`).
        pub const PORTAL_SUSPENDED: u8 = b's';
        /// `ReadyForQuery` (`'Z'`).
        pub const READY_FOR_QUERY: u8 = b'Z';
        /// `RowDescription` (`'T'`).
        pub const ROW_DESCRIPTION: u8 = b'T';
    }

    /// Frontend (client to server) message type bytes.
    pub mod frontend {
        /// `Bind` (`'B'`).
        pub const BIND: u8 = b'B';
        /// `Close` (`'C'`).
        pub const CLOSE: u8 = b'C';
        /// `CopyData` (`'d'`).
        pub const COPY_DATA: u8 = b'd';
        /// `CopyDone` (`'c'`).
        pub const COPY_DONE: u8 = b'c';
        /// `CopyFail` (`'f'`).
        pub const COPY_FAIL: u8 = b'f';
        /// `Describe` (`'D'`).
        pub const DESCRIBE: u8 = b'D';
        /// `Execute` (`'E'`).
        pub const EXECUTE: u8 = b'E';
        /// `Flush` (`'H'`).
        pub const FLUSH: u8 = b'H';
        /// `Parse` (`'P'`).
        pub const PARSE: u8 = b'P';
        /// `Query` (`'Q'`).
        pub const QUERY: u8 = b'Q';
        /// `PasswordMessage`, `SASLInitialResponse`, and `SASLResponse` (`'p'`).
        pub const PASSWORD: u8 = b'p';
        /// `Sync` (`'S'`).
        pub const SYNC: u8 = b'S';
        /// `Terminate` (`'X'`).
        pub const TERMINATE: u8 = b'X';
    }
}

/// The wire format of a parameter value or result column.
///
/// PostgreSQL uses `0` for text and `1` for binary. The protocol layer only
/// validates that a received value is one of those two codes; deciding which
/// format to request belongs to the connection / type layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FormatCode {
    /// Text format (`0`), PostgreSQL's default.
    Text,
    /// Binary format (`1`).
    Binary,
}

impl FormatCode {
    /// Decodes a `format code` field (`Int16`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when `value` is neither `0` nor `1`.
    pub fn from_wire_i16(value: i16) -> Result<Self, Error> {
        match value {
            0 => Ok(Self::Text),
            1 => Ok(Self::Binary),
            other => Err(Error::Protocol(format!(
                "invalid format code {other}; expected 0 (text) or 1 (binary)"
            ))),
        }
    }

    /// Decodes the `Int8` "overall format" field of copy responses.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when `value` is neither `0` nor `1`.
    pub fn from_wire_u8(value: u8) -> Result<Self, Error> {
        match value {
            0 => Ok(Self::Text),
            1 => Ok(Self::Binary),
            other => Err(Error::Protocol(format!(
                "invalid copy format {other}; expected 0 (text) or 1 (binary)"
            ))),
        }
    }

    /// Encodes this format as the `Int16` used by `Bind` and `RowDescription`.
    pub const fn to_wire_i16(self) -> i16 {
        match self {
            Self::Text => 0,
            Self::Binary => 1,
        }
    }
}

/// Transaction status reported by `ReadyForQuery`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransactionStatus {
    /// `'I'`: not inside a transaction block.
    Idle,
    /// `'T'`: inside a transaction block.
    InTransaction,
    /// `'E'`: inside a failed transaction block; only a rollback can leave it.
    FailedTransaction,
}

impl TransactionStatus {
    /// Decodes the one-byte status carried by `ReadyForQuery`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] for any byte other than `I`, `T`, or `E`.
    pub fn from_wire(byte: u8) -> Result<Self, Error> {
        match byte {
            b'I' => Ok(Self::Idle),
            b'T' => Ok(Self::InTransaction),
            b'E' => Ok(Self::FailedTransaction),
            other => Err(Error::Protocol(format!(
                "invalid transaction status byte {other:#04x}; expected 'I', 'T', or 'E'"
            ))),
        }
    }
}

/// A bounds-checked cursor over a borrowed wire buffer.
///
/// `Cursor` never allocates and never panics: every failure is an
/// [`Error::Protocol`]. It is crate-private because it is an implementation
/// detail of the decoders; callers see typed messages instead.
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
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when fewer than `len` bytes remain.
    pub(crate) fn take(&mut self, len: usize, what: &str) -> Result<&'a [u8], Error> {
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
    pub(crate) fn take_u8(&mut self, what: &str) -> Result<u8, Error> {
        let Some((&byte, tail)) = self.bytes.split_first() else {
            return Err(Error::Protocol(format!("truncated {what}")));
        };
        self.bytes = tail;
        Ok(byte)
    }

    /// Consumes a big-endian signed 16-bit integer.
    pub(crate) fn take_i16(&mut self, what: &str) -> Result<i16, Error> {
        let bytes = self.take(2, what)?;
        let Ok(array) = <[u8; 2]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid i16 encoding for {what}")));
        };
        Ok(i16::from_be_bytes(array))
    }

    /// Consumes a big-endian unsigned 16-bit integer.
    pub(crate) fn take_u16(&mut self, what: &str) -> Result<u16, Error> {
        let bytes = self.take(2, what)?;
        let Ok(array) = <[u8; 2]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid u16 encoding for {what}")));
        };
        Ok(u16::from_be_bytes(array))
    }

    /// Consumes a big-endian signed 32-bit integer.
    pub(crate) fn take_i32(&mut self, what: &str) -> Result<i32, Error> {
        let bytes = self.take(4, what)?;
        let Ok(array) = <[u8; 4]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid i32 encoding for {what}")));
        };
        Ok(i32::from_be_bytes(array))
    }

    /// Consumes a big-endian unsigned 32-bit integer.
    pub(crate) fn take_u32(&mut self, what: &str) -> Result<u32, Error> {
        let bytes = self.take(4, what)?;
        let Ok(array) = <[u8; 4]>::try_from(bytes) else {
            return Err(Error::Protocol(format!("invalid u32 encoding for {what}")));
        };
        Ok(u32::from_be_bytes(array))
    }

    /// Consumes a NUL-terminated UTF-8 string.
    ///
    /// The returned slice borrows directly from the input buffer (no
    /// allocation, no copy).
    pub(crate) fn take_cstr(&mut self, what: &str) -> Result<&'a str, Error> {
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

    /// Fails when any byte remains, naming the message in the error.
    pub(crate) fn finish(self, what: &str) -> Result<(), Error> {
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
