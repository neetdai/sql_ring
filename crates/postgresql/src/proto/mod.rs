//! Hand-written PostgreSQL v3 wire protocol: **sans-io** and **zero-copy**.
//!
//! This module owns the byte-level protocol only. It has no sockets, no
//! tasks, and no dependency on compio or any other runtime: the caller
//! supplies input bytes and output buffers. The IO layer is responsible for
//! reading into an accumulation buffer, applying timeouts, and writing the
//! encoded bytes.
//!
//! # Direction
//!
//! - **Decoding** is provided for backend (server → client) messages through
//!   [`decode_backend_frame`] and [`decode_backend_message`]. Strings and
//!   byte slices in [`BackendMessage`] borrow from the caller's input buffer.
//!   Decoding a valid message allocates nothing.
//! - **Encoding** is provided for frontend (client → server) messages through
//!   the `encode_*` functions. Each encoder writes directly into the caller's
//!   `Vec<u8>`; no intermediate message buffer or `String` is created.
//!
//! # Incremental decoding
//!
//! The protocol layer does not own a read buffer. Callers follow this pattern:
//!
//! ```text
//! append bytes from read() to `buf`
//! loop {
//!     match decode_backend_message(&buf) {
//!         Ok(Some((message, consumed))) => {
//!             handle(message)?;          // message borrows `buf`
//!             buf.drain(..consumed);      // safe: `message` is no longer used
//!         }
//!         Ok(None) => break,              // wait for more bytes
//!         Err(error) => return Err(error), // protocol error; drop connection
//!     }
//! }
//! ```
//!
//! An incomplete frame returns `Ok(None)`; an invalid length, unknown tag, or
//! malformed body returns [`Error::Protocol`](ring_orm_db::Error::Protocol).
//! Decoders never panic.
//!
//! # Examples
//!
//! Encode a startup packet and a simple query into the same stream:
//!
//! ```
//! use ring_orm_postgresql::proto::{encode_query, encode_startup, encode_sync};
//!
//! let mut wire = Vec::new();
//! encode_startup(&mut wire, &[("user", "postgres")])?;
//! encode_query(&mut wire, "SELECT 1")?;
//! encode_sync(&mut wire);
//!
//! assert_eq!(wire.len(), 23 + 14 + 5);
//! # Ok::<(), ring_orm_postgresql::Error>(())
//! ```
//!
//! Decode every complete message from an accumulated buffer:
//!
//! ```
//! use ring_orm_postgresql::proto::{decode_backend_message, BackendMessage};
//!
//! let wire = [
//!     b'1', 0, 0, 0, 4,       // ParseComplete
//!     b'2', 0, 0, 0, 4,       // BindComplete
//!     b'Z', 0, 0, 0, 5, b'I', // ReadyForQuery
//!     b'Z', 0, 0, 0, 5, b'I', // second message, left for the next call
//! ];
//!
//! let mut rest = &wire[..];
//! let mut decoded = 0;
//! while let Some((message, consumed)) = decode_backend_message(rest)? {
//!     rest = &rest[consumed..];
//!     decoded += 1;
//!     if matches!(message, BackendMessage::ReadyForQuery(_)) {
//!         break;
//!     }
//! }
//!
//! assert_eq!(decoded, 3);
//! assert_eq!(rest.len(), 6);
//! # Ok::<(), ring_orm_postgresql::Error>(())
//! ```

mod auth;
mod detail;
mod encode;
mod frame;
mod message;
mod row;
mod wire;

pub use auth::{Authentication, SaslMechanisms, SaslMechanismsIter};
pub use detail::{
    CopyFormatIter, CopyResponse, DiagnosticFields, DiagnosticFieldsIter, NegotiateProtocolVersion,
    NegotiateProtocolVersionOptionsIter,
};
pub use encode::{
    StatementOrPortal, encode_bind, encode_cancel_request, encode_close, encode_copy_data,
    encode_copy_done, encode_copy_fail, encode_describe, encode_execute, encode_flush,
    encode_parse, encode_password, encode_query, encode_sasl_initial_response,
    encode_sasl_response, encode_ssl_request, encode_startup, encode_sync, encode_terminate,
};
pub use frame::{BackendFrame, decode_backend_frame};
pub use message::{BackendMessage, decode_backend_message};
pub use row::{
    DataRow, DataRowIter, FieldDescription, ParameterDescription, ParameterDescriptionIter,
    RowDescription, RowDescriptionIter,
};
pub use wire::{
    CANCEL_REQUEST_CODE, FormatCode, PROTOCOL_VERSION_3_0, SSL_REQUEST_CODE, TransactionStatus, tag,
};
