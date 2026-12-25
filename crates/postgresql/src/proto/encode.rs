//! Encoding of frontend (client → server) PostgreSQL messages.
//!
//! Every encoder appends exactly one message to the caller-provided buffer.
//! Message bytes are written in place: there is no intermediate body buffer,
//! and strings/parameters are copied straight from the `&str` / `&[u8]` the
//! caller passes in.
//!
//! # Buffer contract
//!
//! - On success the buffer grows by the encoded message.
//! - On error (a NUL byte inside a protocol string, or a length exceeding
//!   `i32::MAX`) the buffer is restored to its previous length, so a failed
//!   encode never leaves a half-written message behind.
//! - The buffer is treated as a stream: appending several messages in a row
//!   produces the pipelined sequence the server expects.

use ring_orm_db::{Error, Result};

use super::wire::{
    CANCEL_REQUEST_CODE, FormatCode, PROTOCOL_VERSION_3_0, SSL_REQUEST_CODE, tag::frontend,
};

/// Identifies which prepared object a `Describe` or `Close` message targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatementOrPortal {
    /// A prepared statement (`'S'`).
    Statement,
    /// A portal (`'P'`).
    Portal,
}

impl StatementOrPortal {
    const fn wire(self) -> u8 {
        match self {
            Self::Statement => b'S',
            Self::Portal => b'P',
        }
    }
}

/// Writes fields of a message body into the output buffer.
///
/// This is an internal helper; callers only see the `encode_*` functions.
struct BodyWriter<'a> {
    buf: &'a mut Vec<u8>,
}

impl BodyWriter<'_> {
    fn u8(&mut self, value: u8) {
        self.buf.push(value);
    }

    fn i16(&mut self, value: i16) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn i32(&mut self, value: i32) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.buf.extend_from_slice(&value.to_be_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// Writes a NUL-terminated protocol string.
    fn cstr(&mut self, value: &str) -> Result<()> {
        if value.as_bytes().contains(&0) {
            return Err(Error::Protocol(
                "protocol string contains a NUL byte".into(),
            ));
        }
        self.buf.extend_from_slice(value.as_bytes());
        self.buf.push(0);
        Ok(())
    }

    /// Writes a `count` field, rejecting values that do not fit in `Int16`.
    fn count_i16(&mut self, count: usize, what: &str) -> Result<()> {
        let count = i16::try_from(count)
            .map_err(|_| Error::Protocol(format!("{what} count {count} exceeds i16::MAX")))?;
        self.i16(count);
        Ok(())
    }

    /// Writes a length-prefixed value where `None` is encoded as length `-1`.
    fn nullable_bytes(&mut self, value: Option<&[u8]>) -> Result<()> {
        match value {
            None => {
                self.i32(-1);
                Ok(())
            }
            Some(bytes) => {
                let length = i32::try_from(bytes.len()).map_err(|_| {
                    Error::Protocol(format!("value of {} bytes exceeds i32::MAX", bytes.len()))
                })?;
                self.i32(length);
                self.bytes(bytes);
                Ok(())
            }
        }
    }
}

/// Appends a tag + length-prefixed message, restoring the buffer on failure.
fn tagged_message(
    buf: &mut Vec<u8>,
    tag: u8,
    body: impl FnOnce(&mut BodyWriter<'_>) -> Result<()>,
) -> Result<()> {
    let start = buf.len();
    buf.push(tag);
    buf.extend_from_slice(&[0; 4]);

    let write_result = {
        // Reborrow so `buf` is usable again after the writer is dropped.
        let mut writer = BodyWriter { buf: &mut *buf };
        body(&mut writer)
    };

    let result = write_result.and_then(|()| {
        // The length field includes itself and the body, but not the tag.
        let length = buf
            .len()
            .checked_sub(start + 1)
            .and_then(|value| i32::try_from(value).ok());
        let Some(length) = length else {
            return Err(Error::Protocol(
                "frontend message length exceeds i32::MAX".into(),
            ));
        };
        let Some(header) = buf.get_mut(start + 1..start + 5) else {
            return Err(Error::Protocol(
                "internal error: frontend message length field is missing".into(),
            ));
        };
        header.copy_from_slice(&length.to_be_bytes());
        Ok(())
    });

    if result.is_err() {
        buf.truncate(start);
    }
    result
}

/// Appends an untagged startup packet, restoring the buffer on failure.
fn startup_packet(
    buf: &mut Vec<u8>,
    body: impl FnOnce(&mut BodyWriter<'_>) -> Result<()>,
) -> Result<()> {
    let start = buf.len();
    buf.extend_from_slice(&[0; 4]);

    let write_result = {
        let mut writer = BodyWriter { buf: &mut *buf };
        body(&mut writer)
    };

    let result = write_result.and_then(|()| {
        // Startup packet lengths include the length field itself.
        let length = i32::try_from(buf.len() - start)
            .map_err(|_| Error::Protocol("startup packet length exceeds i32::MAX".into()))?;
        let Some(header) = buf.get_mut(start..start + 4) else {
            return Err(Error::Protocol(
                "internal error: startup packet length field is missing".into(),
            ));
        };
        header.copy_from_slice(&length.to_be_bytes());
        Ok(())
    });

    if result.is_err() {
        buf.truncate(start);
    }
    result
}

/// Appends a message that has no body (for example `Sync`).
fn empty_message(buf: &mut Vec<u8>, tag: u8) {
    buf.extend_from_slice(&[tag, 0, 0, 0, 4]);
}

/// Appends a `StartupMessage` carrying `(name, value)` run-time parameters.
///
/// The startup packet has no type tag: it starts directly with the four-byte
/// length. `parameters` are written in order as NUL-terminated pairs and
/// terminated by a final zero byte. The connection layer is responsible for
/// supplying the required parameters (for example `user`); this function only
/// checks that names are non-empty and that no string contains NUL.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when a name is empty, a name or value contains
/// NUL, or the packet exceeds `i32::MAX` bytes. On error `buf` is unchanged.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::encode_startup;
///
/// let mut out = Vec::new();
/// encode_startup(&mut out, &[("user", "postgres")])?;
///
/// // length (23) = 4 (length field) + 4 (protocol 3.0)
/// //               + 5 ("user\0") + 9 ("postgres\0") + 1 (terminator)
/// assert_eq!(&out[..4], &[0, 0, 0, 23]);
/// assert_eq!(&out[4..8], &[0, 3, 0, 0]);
/// assert_eq!(&out[8..], &b"user\0postgres\0\0"[..]);
/// # Ok::<(), ring_orm_postgresql::Error>(())
/// ```
pub fn encode_startup(buf: &mut Vec<u8>, parameters: &[(&str, &str)]) -> Result<()> {
    startup_packet(buf, |writer| {
        writer.i32(PROTOCOL_VERSION_3_0);
        for &(name, value) in parameters {
            if name.is_empty() {
                return Err(Error::Protocol(
                    "startup parameter name must not be empty".into(),
                ));
            }
            writer.cstr(name)?;
            writer.cstr(value)?;
        }
        writer.u8(0);
        Ok(())
    })
}

/// Appends an `SSLRequest` packet.
///
/// The server answers with a single byte: `'S'` to accept TLS or `'N'` to
/// refuse it. The bytes after that byte are protocol messages, not part of
/// the SSL request.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::encode_ssl_request;
///
/// let mut out = Vec::new();
/// encode_ssl_request(&mut out);
/// assert_eq!(out, [0, 0, 0, 8, 0x04, 0xD2, 0x16, 0x2F]);
/// ```
pub fn encode_ssl_request(buf: &mut Vec<u8>) {
    buf.extend_from_slice(&8i32.to_be_bytes());
    buf.extend_from_slice(&SSL_REQUEST_CODE.to_be_bytes());
}

/// Appends a `CancelRequest` packet for a running backend.
///
/// A cancel request must be sent on a **new** connection; the server closes
/// that connection after processing it. The key values come from
/// [`BackendKeyData`](super::BackendMessage::BackendKeyData) received on the
/// original connection.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::encode_cancel_request;
///
/// let mut out = Vec::new();
/// encode_cancel_request(&mut out, 42, 7);
/// assert_eq!(
///     out,
///     [0, 0, 0, 16, 0x04, 0xD2, 0x16, 0x2E, 0, 0, 0, 42, 0, 0, 0, 7]
/// );
/// ```
pub fn encode_cancel_request(buf: &mut Vec<u8>, process_id: i32, secret_key: i32) {
    buf.extend_from_slice(&16i32.to_be_bytes());
    buf.extend_from_slice(&CANCEL_REQUEST_CODE.to_be_bytes());
    buf.extend_from_slice(&process_id.to_be_bytes());
    buf.extend_from_slice(&secret_key.to_be_bytes());
}

/// Appends a `Query` message (simple query protocol).
///
/// `sql` is copied into the message as a NUL-terminated string. Values should
/// still be sent as parameters where possible; ring-orm's public API never
/// accepts runtime SQL strings.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `sql` contains a NUL byte or the message
/// exceeds `i32::MAX` bytes. On error `buf` is unchanged.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::encode_query;
///
/// let mut out = Vec::new();
/// encode_query(&mut out, "SELECT 1")?;
/// assert_eq!(&out[..], b"Q\0\0\0\x0dSELECT 1\0");
/// # Ok::<(), ring_orm_postgresql::Error>(())
/// ```
pub fn encode_query(buf: &mut Vec<u8>, sql: &str) -> Result<()> {
    tagged_message(buf, frontend::QUERY, |writer| {
        writer.cstr(sql)?;
        Ok(())
    })
}

/// Appends a `Parse` message: create a prepared statement from `sql`.
///
/// `statement` may be empty (the unnamed statement); `parameter_type_oids`
/// lists the OID of each parameter type, in placeholder order. An empty list
/// lets the server infer the types.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when a string contains NUL, the OID count
/// exceeds `i16::MAX`, or the message exceeds `i32::MAX` bytes. On error
/// `buf` is unchanged.
pub fn encode_parse(
    buf: &mut Vec<u8>,
    statement: &str,
    sql: &str,
    parameter_type_oids: &[u32],
) -> Result<()> {
    tagged_message(buf, frontend::PARSE, |writer| {
        writer.cstr(statement)?;
        writer.cstr(sql)?;
        writer.count_i16(parameter_type_oids.len(), "parameter type")?;
        for &oid in parameter_type_oids {
            writer.u32(oid);
        }
        Ok(())
    })
}

/// Appends a `Bind` message: bind parameter values to a prepared statement.
///
/// `parameter_formats` may be empty (all text), one entry (applies to every
/// parameter), or one entry per parameter. `result_formats` uses the same
/// rule for the columns of the result; because this encoder does not know
/// the result column count, only the count itself is validated here.
///
/// `parameters` entries are `None` for SQL `NULL` and `Some(bytes)` otherwise.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `parameter_formats` has a count other
/// than 0, 1, or `parameters.len()`, when a string contains NUL, when a
/// count exceeds `i16::MAX`, when a value exceeds `i32::MAX` bytes, or when
/// the message exceeds `i32::MAX` bytes. On error `buf` is unchanged.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::{encode_bind, FormatCode};
///
/// let mut out = Vec::new();
/// encode_bind(
///     &mut out,
///     "",                       // unnamed portal
///     "find_user",              // prepared statement
///     &[FormatCode::Text],      // applies to both parameters
///     &[None, Some(b"42")],     // NULL and "42"
///     &[],                      // all result columns in text format
/// )?;
/// assert_eq!(out[0], b'B');
/// # Ok::<(), ring_orm_postgresql::Error>(())
/// ```
pub fn encode_bind(
    buf: &mut Vec<u8>,
    portal: &str,
    statement: &str,
    parameter_formats: &[FormatCode],
    parameters: &[Option<&[u8]>],
    result_formats: &[FormatCode],
) -> Result<()> {
    if parameter_formats.len() > 1 && parameter_formats.len() != parameters.len() {
        return Err(Error::Protocol(format!(
            "Bind parameter format count {} must be 0, 1, or equal to the parameter count {}",
            parameter_formats.len(),
            parameters.len()
        )));
    }

    tagged_message(buf, frontend::BIND, |writer| {
        writer.cstr(portal)?;
        writer.cstr(statement)?;

        writer.count_i16(parameter_formats.len(), "parameter format")?;
        for &format in parameter_formats {
            writer.i16(format.to_wire_i16());
        }

        writer.count_i16(parameters.len(), "parameter")?;
        for value in parameters {
            writer.nullable_bytes(*value)?;
        }

        writer.count_i16(result_formats.len(), "result format")?;
        for &format in result_formats {
            writer.i16(format.to_wire_i16());
        }
        Ok(())
    })
}

/// Appends a `Describe` message for a prepared statement or a portal.
///
/// Describing a statement yields `ParameterDescription` (and, if the
/// statement returns rows, `RowDescription`); describing a portal yields
/// `RowDescription` or `NoData`.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `name` contains NUL or the message
/// exceeds `i32::MAX` bytes. On error `buf` is unchanged.
pub fn encode_describe(buf: &mut Vec<u8>, target: StatementOrPortal, name: &str) -> Result<()> {
    tagged_message(buf, frontend::DESCRIBE, |writer| {
        writer.u8(target.wire());
        writer.cstr(name)?;
        Ok(())
    })
}

/// Appends an `Execute` message for a portal.
///
/// `max_rows` of `0` means "no limit"; a positive value suspends the portal
/// after that many rows and makes the server reply `PortalSuspended`.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `max_rows` is negative, `portal` contains
/// NUL, or the message exceeds `i32::MAX` bytes. On error `buf` is unchanged.
pub fn encode_execute(buf: &mut Vec<u8>, portal: &str, max_rows: i32) -> Result<()> {
    if max_rows < 0 {
        return Err(Error::Protocol(format!(
            "Execute max_rows {max_rows} must not be negative"
        )));
    }
    tagged_message(buf, frontend::EXECUTE, |writer| {
        writer.cstr(portal)?;
        writer.i32(max_rows);
        Ok(())
    })
}

/// Appends a `Close` message for a prepared statement or a portal.
///
/// The server replies `CloseComplete`; the object's resources are released.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `name` contains NUL or the message
/// exceeds `i32::MAX` bytes. On error `buf` is unchanged.
pub fn encode_close(buf: &mut Vec<u8>, target: StatementOrPortal, name: &str) -> Result<()> {
    tagged_message(buf, frontend::CLOSE, |writer| {
        writer.u8(target.wire());
        writer.cstr(name)?;
        Ok(())
    })
}

/// Appends a `Sync` message: end the current extended-query cycle.
///
/// The server responds with `ReadyForQuery` once it has processed everything
/// before the `Sync`. This message has no body and cannot fail.
pub fn encode_sync(buf: &mut Vec<u8>) {
    empty_message(buf, frontend::SYNC);
}

/// Appends a `Flush` message: force the server to send buffered responses.
///
/// Unlike `Sync`, `Flush` does not end the extended-query cycle. This
/// message has no body and cannot fail.
pub fn encode_flush(buf: &mut Vec<u8>) {
    empty_message(buf, frontend::FLUSH);
}

/// Appends a `Terminate` message: close the connection gracefully.
///
/// No response is expected. This message has no body and cannot fail.
pub fn encode_terminate(buf: &mut Vec<u8>) {
    empty_message(buf, frontend::TERMINATE);
}

/// Appends a `PasswordMessage` carrying a cleartext password.
///
/// Used after `AuthenticationCleartextPassword`. For MD5 or SASL
/// authentication, send the corresponding response instead.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `password` contains NUL or the message
/// exceeds `i32::MAX` bytes. On error `buf` is unchanged.
pub fn encode_password(buf: &mut Vec<u8>, password: &str) -> Result<()> {
    tagged_message(buf, frontend::PASSWORD, |writer| {
        writer.cstr(password)?;
        Ok(())
    })
}

/// Appends a `SASLInitialResponse` message.
///
/// `mechanism` is one of the names from
/// [`Authentication::Sasl`](super::Authentication::Sasl), for example
/// `"SCRAM-SHA-256"`. `initial_response` is the mechanism's first client
/// message; `None` sends length `-1` (an empty initial response).
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `mechanism` contains NUL, the response
/// exceeds `i32::MAX` bytes, or the message exceeds `i32::MAX` bytes. On
/// error `buf` is unchanged.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::encode_sasl_initial_response;
///
/// let mut out = Vec::new();
/// encode_sasl_initial_response(&mut out, "SCRAM-SHA-256", Some(b"n,,n=,r=abc"))?;
/// assert_eq!(out[0], b'p');
/// # Ok::<(), ring_orm_postgresql::Error>(())
/// ```
pub fn encode_sasl_initial_response(
    buf: &mut Vec<u8>,
    mechanism: &str,
    initial_response: Option<&[u8]>,
) -> Result<()> {
    tagged_message(buf, frontend::PASSWORD, |writer| {
        writer.cstr(mechanism)?;
        writer.nullable_bytes(initial_response)?;
        Ok(())
    })
}

/// Appends a `SASLResponse` message with raw SASL payload bytes.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `data` exceeds `i32::MAX` bytes. On
/// error `buf` is unchanged.
pub fn encode_sasl_response(buf: &mut Vec<u8>, data: &[u8]) -> Result<()> {
    tagged_message(buf, frontend::PASSWORD, |writer| {
        writer.bytes(data);
        Ok(())
    })
}

/// Appends a `CopyData` message carrying one chunk of COPY payload.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `data` exceeds `i32::MAX` bytes. On
/// error `buf` is unchanged.
pub fn encode_copy_data(buf: &mut Vec<u8>, data: &[u8]) -> Result<()> {
    tagged_message(buf, frontend::COPY_DATA, |writer| {
        writer.bytes(data);
        Ok(())
    })
}

/// Appends a `CopyDone` message, completing a COPY IN operation.
///
/// This message has no body and cannot fail.
pub fn encode_copy_done(buf: &mut Vec<u8>) {
    empty_message(buf, frontend::COPY_DONE);
}

/// Appends a `CopyFail` message explaining why COPY was aborted.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `message` contains NUL or the message
/// exceeds `i32::MAX` bytes. On error `buf` is unchanged.
pub fn encode_copy_fail(buf: &mut Vec<u8>, message: &str) -> Result<()> {
    tagged_message(buf, frontend::COPY_FAIL, |writer| {
        writer.cstr(message)?;
        Ok(())
    })
}
