//! Encoding of client commands (`COM_*`) and their command bytes.
//!
//! Every encoder appends a complete single-packet message to the caller's
//! buffer. The caller supplies the command's starting sequence id (normally
//! `0`); MySQL increments it for every packet in the exchange.
//!
//! Payload bytes are copied straight from the caller's slices into the output
//! buffer: no intermediate `Vec` is created for the SQL text, database name, or
//! statement parameters.

use ring_orm_db::{Error, Result};

use super::column::ColumnType;
use super::frame::packet;

/// MySQL command bytes (`COM_*`).
///
/// The constants keep MySQL's wire names but drop the `COM_` prefix because
/// the module name already carries it, for example `command::QUERY`.
pub mod command {
    /// `COM_QUIT` (`0x01`): close the connection. No response is sent.
    pub const QUIT: u8 = 0x01;
    /// `COM_INIT_DB` (`0x02`): switch the default database.
    pub const INIT_DB: u8 = 0x02;
    /// `COM_QUERY` (`0x03`): a text-protocol statement.
    pub const QUERY: u8 = 0x03;
    /// `COM_FIELD_LIST` (`0x04`): list table columns (deprecated).
    pub const FIELD_LIST: u8 = 0x04;
    /// `COM_PING` (`0x0E`): round-trip liveness probe.
    pub const PING: u8 = 0x0E;
    /// `COM_CHANGE_USER` (`0x11`): re-authenticate on the same connection.
    pub const CHANGE_USER: u8 = 0x11;
    /// `COM_STMT_PREPARE` (`0x16`): create a prepared statement.
    pub const STMT_PREPARE: u8 = 0x16;
    /// `COM_STMT_EXECUTE` (`0x17`): execute a prepared statement.
    pub const STMT_EXECUTE: u8 = 0x17;
    /// `COM_STMT_SEND_LONG_DATA` (`0x18`): stream one parameter value.
    pub const STMT_SEND_LONG_DATA: u8 = 0x18;
    /// `COM_STMT_CLOSE` (`0x19`): deallocate a prepared statement. No response
    /// is sent.
    pub const STMT_CLOSE: u8 = 0x19;
    /// `COM_STMT_RESET` (`0x1A`): reset a prepared statement for re-execution.
    pub const STMT_RESET: u8 = 0x1A;
    /// `COM_SET_OPTION` (`0x1B`): enable/disable multi-statements.
    pub const SET_OPTION: u8 = 0x1B;
    /// `COM_STMT_FETCH` (`0x1C`): fetch rows from a server-side cursor.
    pub const STMT_FETCH: u8 = 0x1C;
    /// `COM_RESET_CONNECTION` (`0x1F`): reset session state without
    /// re-authenticating.
    pub const RESET_CONNECTION: u8 = 0x1F;
}

/// One parameter of a `COM_STMT_EXECUTE` message.
///
/// `value` is the complete MySQL binary-protocol value *including any
/// length prefix the type requires*. Fixed-width numeric types must carry
/// exactly the number of little-endian bytes their type specifies (for example
/// four bytes for [`ColumnType::Long`]); variable-width types such as
/// `VARCHAR` or `BLOB` must carry their own length-encoded prefix. `None`
/// means SQL `NULL` and is represented only in the NULL bitmap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatementParam<'a> {
    /// MySQL wire type of the parameter.
    pub param_type: ColumnType,
    /// Sets the type's unsigned flag in the type list.
    pub unsigned: bool,
    /// Already-encoded binary-protocol value, or `None` for SQL `NULL`.
    pub value: Option<&'a [u8]>,
}

/// Appends `COM_PING`.
///
/// # Errors
///
/// Returns [`Error::Protocol`] only if the packet cannot be encoded.
pub fn encode_ping(buf: &mut Vec<u8>, sequence_id: u8) -> Result<()> {
    packet(buf, sequence_id, |out| {
        out.push(command::PING);
        Ok(())
    })
}

/// Appends `COM_QUIT`.
///
/// The server closes the connection without sending a response.
///
/// # Errors
///
/// Returns [`Error::Protocol`] only if the packet cannot be encoded.
pub fn encode_quit(buf: &mut Vec<u8>, sequence_id: u8) -> Result<()> {
    packet(buf, sequence_id, |out| {
        out.push(command::QUIT);
        Ok(())
    })
}

/// Appends `COM_QUERY` carrying a text-protocol SQL statement.
///
/// The statement is copied verbatim into the packet; it is length-delimited,
/// not NUL-terminated.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when the message would require continuation or
/// splitting. On error `buf` is unchanged.
pub fn encode_query(buf: &mut Vec<u8>, sequence_id: u8, sql: &str) -> Result<()> {
    packet(buf, sequence_id, |out| {
        out.push(command::QUERY);
        out.extend_from_slice(sql.as_bytes());
        Ok(())
    })
}

/// Appends `COM_INIT_DB` switching the default database.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when the message would require continuation or
/// splitting. On error `buf` is unchanged.
pub fn encode_init_db(buf: &mut Vec<u8>, sequence_id: u8, database: &str) -> Result<()> {
    packet(buf, sequence_id, |out| {
        out.push(command::INIT_DB);
        out.extend_from_slice(database.as_bytes());
        Ok(())
    })
}

/// Appends `COM_STMT_PREPARE` for `sql`.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when the message would require continuation or
/// splitting. On error `buf` is unchanged.
pub fn encode_stmt_prepare(buf: &mut Vec<u8>, sequence_id: u8, sql: &str) -> Result<()> {
    packet(buf, sequence_id, |out| {
        out.push(command::STMT_PREPARE);
        out.extend_from_slice(sql.as_bytes());
        Ok(())
    })
}

/// Appends `COM_STMT_CLOSE` for `statement_id`.
///
/// The server frees the statement and sends no response.
///
/// # Errors
///
/// Returns [`Error::Protocol`] only if the packet cannot be encoded.
pub fn encode_stmt_close(buf: &mut Vec<u8>, sequence_id: u8, statement_id: u32) -> Result<()> {
    encode_statement_command(buf, sequence_id, command::STMT_CLOSE, statement_id)
}

/// Appends `COM_STMT_RESET` for `statement_id`.
///
/// The server replies with an OK or ERR packet.
///
/// # Errors
///
/// Returns [`Error::Protocol`] only if the packet cannot be encoded.
pub fn encode_stmt_reset(buf: &mut Vec<u8>, sequence_id: u8, statement_id: u32) -> Result<()> {
    encode_statement_command(buf, sequence_id, command::STMT_RESET, statement_id)
}

fn encode_statement_command(
    buf: &mut Vec<u8>,
    sequence_id: u8,
    command_byte: u8,
    statement_id: u32,
) -> Result<()> {
    packet(buf, sequence_id, |out| {
        out.push(command_byte);
        out.extend_from_slice(&statement_id.to_le_bytes());
        Ok(())
    })
}

/// Appends `COM_STMT_EXECUTE` for `statement_id` with `params`.
///
/// When `params` is non-empty the payload contains, in order: the NULL bitmap
/// (with MySQL's two-bit offset), the `new_params_bound_flag`, the type list
/// when `new_params_bound` is `true`, and then the non-NULL values. When
/// `params` is empty the bitmap, flag, types, and values are all omitted, as
/// required by the protocol.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when a fixed-width parameter has the wrong
/// byte length, when a [`ColumnType::Null`] parameter carries a value, or when
/// the message would require continuation or splitting. On error `buf` is
/// unchanged.
///
/// # Examples
///
/// A single `LONG` parameter carrying `7`:
///
/// ```
/// use ring_orm_mysql::proto::{ColumnType, StatementParam, encode_stmt_execute};
///
/// let value = 7i32.to_le_bytes();
/// let params = [StatementParam {
///     param_type: ColumnType::Long,
///     unsigned: false,
///     value: Some(&value),
/// }];
/// let mut out = Vec::new();
/// encode_stmt_execute(&mut out, 0, 42, &params, true)?;
///
/// // 4-byte packet header + 0x17 + statement id + flags + iteration count
/// assert_eq!(out[4], 0x17);
/// assert_eq!(out.len(), 4 + 1 + 4 + 1 + 4 + 1 + 1 + 2 + 4);
/// # Ok::<(), ring_orm_mysql::Error>(())
/// ```
pub fn encode_stmt_execute(
    buf: &mut Vec<u8>,
    sequence_id: u8,
    statement_id: u32,
    params: &[StatementParam<'_>],
    new_params_bound: bool,
) -> Result<()> {
    for param in params {
        let Some(value) = param.value else {
            continue;
        };
        if param.param_type == ColumnType::Null {
            return Err(Error::Protocol(
                "a NULL-typed statement parameter must not carry a value".into(),
            ));
        }
        match fixed_binary_width(param.param_type) {
            Some(expected) if value.len() != expected => {
                return Err(Error::Protocol(format!(
                    "statement parameter of type {:?} requires {expected} byte(s), got {}",
                    param.param_type,
                    value.len()
                )));
            }
            _ => {}
        }
    }

    packet(buf, sequence_id, |out| {
        out.push(command::STMT_EXECUTE);
        out.extend_from_slice(&statement_id.to_le_bytes());
        out.push(0); // flags
        out.extend_from_slice(&1u32.to_le_bytes()); // iteration count

        if !params.is_empty() {
            // (num_params + 7 + 2) / 8 bytes; bit i lives at bit i + 2.
            let bitmap_len = params
                .len()
                .checked_add(9)
                .map(|total| total / 8)
                .ok_or_else(|| {
                    Error::Protocol("statement parameter count overflows usize".into())
                })?;
            let bitmap_start = out.len();
            let bitmap_end = bitmap_start.checked_add(bitmap_len).ok_or_else(|| {
                Error::Protocol("statement NULL bitmap offset overflows usize".into())
            })?;
            out.resize(bitmap_end, 0);

            for (index, param) in params.iter().enumerate() {
                if param.value.is_some() {
                    continue;
                }
                let bit = index.checked_add(2).ok_or_else(|| {
                    Error::Protocol("statement parameter index overflows usize".into())
                })?;
                let byte_offset = bit / 8;
                let bit_offset = bit % 8;
                let position = bitmap_start.checked_add(byte_offset).ok_or_else(|| {
                    Error::Protocol("statement NULL bitmap offset overflows usize".into())
                })?;
                let Some(byte) = out.get_mut(position) else {
                    return Err(Error::Protocol(
                        "internal error: statement NULL bitmap lies outside the buffer".into(),
                    ));
                };
                *byte |= 1u8 << bit_offset;
            }

            out.push(u8::from(new_params_bound));
            if new_params_bound {
                for param in params {
                    out.push(param.param_type.to_wire());
                    out.push(if param.unsigned { 0x80 } else { 0x00 });
                }
            }
            for param in params {
                if let Some(value) = param.value {
                    out.extend_from_slice(value);
                }
            }
        }
        Ok(())
    })
}

/// Returns the required byte width of a fixed-size binary-protocol value.
///
/// Variable-width types (strings, blobs, decimals, dates, times) return `None`
/// because they carry their own length prefix.
fn fixed_binary_width(column_type: ColumnType) -> Option<usize> {
    match column_type {
        ColumnType::Tiny => Some(1),
        ColumnType::Short | ColumnType::Year => Some(2),
        ColumnType::Long | ColumnType::Int24 | ColumnType::Float => Some(4),
        ColumnType::LongLong | ColumnType::Double => Some(8),
        _ => None,
    }
}
