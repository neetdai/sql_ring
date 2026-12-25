//! Decoding of backend (server → client) PostgreSQL messages.
//!
//! The entry point is [`decode_backend_message`], which combines framing and
//! message parsing. Every string and byte slice in the returned
//! [`BackendMessage`] borrows from the input buffer; nothing is copied or
//! allocated while decoding a valid message.
//!
//! Container messages (`RowDescription`, `DataRow`, `ParameterDescription`,
//! copy responses, SASL mechanism lists, and diagnostic field lists) validate
//! their complete layout once, then expose zero-copy iterators. This keeps the
//! hot `DataRow` path allocation-free while still rejecting malformed frames
//! at decode time.

use ring_orm_db::{Error, Result};

use super::auth::Authentication;
use super::detail::{CopyResponse, DiagnosticFields, NegotiateProtocolVersion};
use super::frame::{BackendFrame, decode_backend_frame, expect_empty};
use super::row::{DataRow, ParameterDescription, RowDescription};
use super::wire::{Cursor, TransactionStatus, tag::backend};

/// Decodes one complete backend message from the front of `input`.
///
/// # Returns
///
/// - `Ok(None)` when more bytes are needed to complete the frame;
/// - `Ok(Some((message, consumed)))` when one message is available. `consumed`
///   is the number of bytes the frame occupies (`1 + length`), so the caller
///   advances its read buffer by exactly that amount.
///
/// # Errors
///
/// Returns [`Error::Protocol`] for an invalid frame header, an unknown
/// message tag, malformed message fields, invalid UTF-8, or trailing bytes
/// where the message format allows none.
///
/// # Examples
///
/// ```
/// use ring_orm_postgresql::proto::{decode_backend_message, BackendMessage, TransactionStatus};
///
/// // ReadyForQuery: tag 'Z', length 5, status 'I' (idle).
/// let wire = [b'Z', 0, 0, 0, 5, b'I'];
///
/// // An incomplete prefix yields no message and is not an error.
/// assert!(decode_backend_message(&wire[..3])?.is_none());
///
/// let (message, consumed) = decode_backend_message(&wire)?.expect("complete message");
/// assert_eq!(consumed, wire.len());
/// assert_eq!(message, BackendMessage::ReadyForQuery(TransactionStatus::Idle));
/// # Ok::<(), ring_orm_postgresql::Error>(())
/// ```
///
/// # Examples
///
/// Invalid message bodies are rejected with [`Error::Protocol`]:
///
/// ```
/// use ring_orm_postgresql::proto::decode_backend_message;
///
/// // BackendKeyData must contain exactly two Int32 fields (eight bytes).
/// let truncated = [b'K', 0, 0, 0, 8, 0, 0, 0, 1];
/// assert!(decode_backend_message(&truncated).is_err());
/// ```
pub fn decode_backend_message(input: &[u8]) -> Result<Option<(BackendMessage<'_>, usize)>> {
    let Some(frame) = decode_backend_frame(input)? else {
        return Ok(None);
    };
    let consumed = frame.wire_len();
    let message = BackendMessage::parse(frame)?;
    Ok(Some((message, consumed)))
}

/// A decoded backend message.
///
/// All string and byte fields point into the input buffer that produced the
/// message. Unknown message tags are rejected by the decoder instead of being
/// stored as raw bytes: a driver can only safely ignore messages it knows
/// about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendMessage<'a> {
    /// `Authentication` (`'R'`). The payload identifies the next step of the
    /// authentication exchange.
    Authentication(Authentication<'a>),
    /// `BackendKeyData` (`'K'`): values needed to send a `CancelRequest`.
    BackendKeyData {
        /// Backend process id.
        process_id: i32,
        /// Secret key for `CancelRequest`.
        secret_key: i32,
    },
    /// `BindComplete` (`'2'`).
    BindComplete,
    /// `CloseComplete` (`'3'`).
    CloseComplete,
    /// `CommandComplete` (`'C'`): the server's command tag, for example
    /// `"SELECT 1"` or `"INSERT 0 1"`.
    CommandComplete(&'a str),
    /// `CopyData` (`'d'`): one chunk of COPY payload.
    CopyData(&'a [u8]),
    /// `CopyDone` (`'c'`).
    CopyDone,
    /// `CopyInResponse` (`'G'`).
    CopyInResponse(CopyResponse<'a>),
    /// `CopyOutResponse` (`'H'`).
    CopyOutResponse(CopyResponse<'a>),
    /// `CopyBothResponse` (`'W'`).
    CopyBothResponse(CopyResponse<'a>),
    /// `DataRow` (`'D'`): one result row.
    DataRow(DataRow<'a>),
    /// `EmptyQueryResponse` (`'I'`).
    EmptyQueryResponse,
    /// `ErrorResponse` (`'E'`).
    ErrorResponse(DiagnosticFields<'a>),
    /// `FunctionCallResponse` (`'V'`). `None` means the function returned SQL
    /// `NULL`.
    FunctionCallResponse(Option<&'a [u8]>),
    /// `NegotiateProtocolVersion` (`'v'`).
    NegotiateProtocolVersion(NegotiateProtocolVersion<'a>),
    /// `NoData` (`'n'`).
    NoData,
    /// `NoticeResponse` (`'N'`).
    NoticeResponse(DiagnosticFields<'a>),
    /// `NotificationResponse` (`'A'`).
    NotificationResponse {
        /// Process id of the notifying backend.
        process_id: i32,
        /// Notification channel name.
        channel: &'a str,
        /// Notification payload.
        payload: &'a str,
    },
    /// `ParameterDescription` (`'t'`).
    ParameterDescription(ParameterDescription<'a>),
    /// `ParameterStatus` (`'S'`): a run-time parameter change.
    ParameterStatus {
        /// Parameter name, for example `"client_encoding"`.
        name: &'a str,
        /// Parameter value.
        value: &'a str,
    },
    /// `ParseComplete` (`'1'`).
    ParseComplete,
    /// `PortalSuspended` (`'s'`).
    PortalSuspended,
    /// `ReadyForQuery` (`'Z'`): the server has finished handling the current
    /// request and is ready for another one.
    ReadyForQuery(TransactionStatus),
    /// `RowDescription` (`'T'`).
    RowDescription(RowDescription<'a>),
}

impl<'a> BackendMessage<'a> {
    /// Parses a message body from an already framed backend message.
    ///
    /// Using this method instead of [`decode_backend_message`] is useful when
    /// the caller wants to inspect the raw frame first. The returned message
    /// borrows from `frame.body`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] for any malformed or unsupported message.
    pub fn parse(frame: BackendFrame<'a>) -> Result<Self> {
        let body = frame.body;
        let message = match frame.tag {
            backend::AUTHENTICATION => Self::Authentication(Authentication::parse(body)?),
            backend::BACKEND_KEY_DATA => {
                let mut cursor = Cursor::new(body);
                let process_id = cursor.take_i32("BackendKeyData process id")?;
                let secret_key = cursor.take_i32("BackendKeyData secret key")?;
                cursor.finish("BackendKeyData")?;
                Self::BackendKeyData {
                    process_id,
                    secret_key,
                }
            }
            backend::BIND_COMPLETE => {
                expect_empty(body, "BindComplete")?;
                Self::BindComplete
            }
            backend::CLOSE_COMPLETE => {
                expect_empty(body, "CloseComplete")?;
                Self::CloseComplete
            }
            backend::COMMAND_COMPLETE => {
                let mut cursor = Cursor::new(body);
                let tag = cursor.take_cstr("CommandComplete command tag")?;
                cursor.finish("CommandComplete")?;
                Self::CommandComplete(tag)
            }
            backend::COPY_DATA => Self::CopyData(body),
            backend::COPY_DONE => {
                expect_empty(body, "CopyDone")?;
                Self::CopyDone
            }
            backend::COPY_IN_RESPONSE => {
                Self::CopyInResponse(CopyResponse::parse(body, "CopyInResponse")?)
            }
            backend::COPY_OUT_RESPONSE => {
                Self::CopyOutResponse(CopyResponse::parse(body, "CopyOutResponse")?)
            }
            backend::COPY_BOTH_RESPONSE => {
                Self::CopyBothResponse(CopyResponse::parse(body, "CopyBothResponse")?)
            }
            backend::DATA_ROW => Self::DataRow(DataRow::parse(body)?),
            backend::EMPTY_QUERY_RESPONSE => {
                expect_empty(body, "EmptyQueryResponse")?;
                Self::EmptyQueryResponse
            }
            backend::ERROR_RESPONSE => Self::ErrorResponse(DiagnosticFields::parse(body)?),
            backend::FUNCTION_CALL_RESPONSE => {
                let mut cursor = Cursor::new(body);
                let length = cursor.take_i32("FunctionCallResponse length")?;
                let value = if length == -1 {
                    None
                } else {
                    let length = usize::try_from(length).map_err(|_| {
                        Error::Protocol(format!("negative FunctionCallResponse length {length}"))
                    })?;
                    Some(cursor.take(length, "FunctionCallResponse value")?)
                };
                cursor.finish("FunctionCallResponse")?;
                Self::FunctionCallResponse(value)
            }
            backend::NEGOTIATE_PROTOCOL_VERSION => {
                Self::NegotiateProtocolVersion(NegotiateProtocolVersion::parse(body)?)
            }
            backend::NO_DATA => {
                expect_empty(body, "NoData")?;
                Self::NoData
            }
            backend::NOTICE_RESPONSE => Self::NoticeResponse(DiagnosticFields::parse(body)?),
            backend::NOTIFICATION_RESPONSE => {
                let mut cursor = Cursor::new(body);
                let process_id = cursor.take_i32("NotificationResponse process id")?;
                let channel = cursor.take_cstr("NotificationResponse channel")?;
                let payload = cursor.take_cstr("NotificationResponse payload")?;
                cursor.finish("NotificationResponse")?;
                Self::NotificationResponse {
                    process_id,
                    channel,
                    payload,
                }
            }
            backend::PARAMETER_DESCRIPTION => {
                Self::ParameterDescription(ParameterDescription::parse(body)?)
            }
            backend::PARAMETER_STATUS => {
                let mut cursor = Cursor::new(body);
                let name = cursor.take_cstr("ParameterStatus name")?;
                let value = cursor.take_cstr("ParameterStatus value")?;
                cursor.finish("ParameterStatus")?;
                Self::ParameterStatus { name, value }
            }
            backend::PARSE_COMPLETE => {
                expect_empty(body, "ParseComplete")?;
                Self::ParseComplete
            }
            backend::PORTAL_SUSPENDED => {
                expect_empty(body, "PortalSuspended")?;
                Self::PortalSuspended
            }
            backend::READY_FOR_QUERY => {
                let mut cursor = Cursor::new(body);
                let status = cursor.take_u8("ReadyForQuery status")?;
                cursor.finish("ReadyForQuery")?;
                Self::ReadyForQuery(TransactionStatus::from_wire(status)?)
            }
            backend::ROW_DESCRIPTION => Self::RowDescription(RowDescription::parse(body)?),
            other => {
                return Err(Error::Protocol(format!(
                    "unknown backend message tag {other:#04x}"
                )));
            }
        };
        Ok(message)
    }
}
