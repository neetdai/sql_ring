//! Hand-written MySQL wire protocol: **sans-io** and **zero-copy**.
//!
//! This module owns the byte-level protocol only. It has no sockets, no
//! tasks, and no dependency on compio or any other runtime: the caller supplies
//! input bytes and output buffers. The IO layer is responsible for reading into
//! an accumulation buffer, applying timeouts, and writing the encoded bytes.
//!
//! # Scope
//!
//! - **Packet framing** ([`decode_packet`], [`encode_packet`]): the four-byte
//!   length/sequence header and payload.
//! - **Handshake** ([`HandshakeV10`], [`HandshakeResponse`],
//!   [`encode_handshake_response`], [`encode_ssl_request`]).
//! - **Authentication messages** ([`decode_auth_switch_request`],
//!   [`decode_auth_more_data`]): parsing only. Computing the
//!   `mysql_native_password` / `caching_sha2_password` responses belongs to the
//!   connection/authentication layer.
//! - **Commands** (`COM_QUERY`, `COM_PING`, `COM_QUIT`, `COM_STMT_PREPARE`,
//!   `COM_STMT_EXECUTE`, `COM_STMT_CLOSE`, ...).
//! - **Responses** ([`decode_ok_packet`], [`decode_error_packet`],
//!   [`decode_eof_packet`], [`decode_prepare_ok`], column definitions, and text /
//!   binary rows).
//!
//! MySQL has no single message tag byte: interpretation of a packet depends on
//! the current protocol phase (for example, `0x01` is `AuthMoreData` during
//! authentication but a result-set column count of one after a query). The
//! connection state machine chooses the appropriate typed decoder.
//!
//! # Zero-copy and allocation
//!
//! - **Decoding**: every string and byte slice in decoded messages borrows from
//!   the caller's input buffer. Validating and decoding a message allocates
//!   nothing. `BinaryRow` additionally borrows the result set's column types and
//!   validates values against them.
//! - **Encoding**: every encoder appends to the caller's `Vec<u8>` directly.
//!   On error the buffer is restored to its previous length, so a failed encode
//!   never leaves a half-written packet behind.
//!
//! Strings on the wire are treated as UTF-8. ring-orm connects with a UTF-8
//! character set (for example `utf8mb4`); a non-UTF-8 string is reported as a
//! protocol error rather than being silently replaced.
//!
//! # Incremental decoding and packets
//!
//! [`decode_packet`] is a pure function over a borrowed slice: it returns
//! `Ok(None)` for an incomplete header or payload and `Ok(Some(...))` for one
//! complete packet. A payload of exactly [`MAX_PACKET_PAYLOAD`] bytes marks a
//! continuation packet ([`Packet::is_continuation`]); assembling multi-packet
//! messages is the responsibility of the caller. The encoders produce complete
//! single-packet messages and reject payloads that would need continuation or
//! splitting.
//!
//! # Examples
//!
//! Encode a simple query and decode it back from the wire bytes:
//!
//! ```
//! use ring_orm_mysql::proto::{decode_packet, encode_query};
//!
//! let mut wire = Vec::new();
//! encode_query(&mut wire, 0, "SELECT 1")?;
//!
//! let (packet, consumed) = decode_packet(&wire)?.expect("one complete packet");
//! assert_eq!(consumed, wire.len());
//! assert_eq!(packet.sequence_id, 0);
//! assert_eq!(packet.payload, b"\x03SELECT 1");
//! # Ok::<(), ring_orm_mysql::Error>(())
//! ```
//!
//! Decode a server OK packet:
//!
//! ```
//! use ring_orm_mysql::proto::decode_ok_packet;
//!
//! // header=0, affected_rows=3, last_insert_id=0, status=0x0002, warnings=0
//! let payload = [0x00, 0x03, 0x00, 0x02, 0x00, 0x00, 0x00];
//! let ok = decode_ok_packet(&payload)?;
//! assert_eq!(ok.affected_rows, 3);
//! assert_eq!(ok.status_flags, 0x0002);
//! # Ok::<(), ring_orm_mysql::Error>(())
//! ```

mod column;
mod commands;
mod frame;
mod handshake;
mod response;
mod row;
mod wire;

pub use column::{ColumnDefinition, ColumnType, column_flags};
pub use commands::{
    StatementParam, command, encode_init_db, encode_ping, encode_query, encode_quit,
    encode_stmt_close, encode_stmt_execute, encode_stmt_prepare, encode_stmt_reset,
};
pub use frame::{Packet, decode_packet, encode_packet};
pub use handshake::{
    HandshakeResponse, HandshakeV10, encode_handshake_response, encode_ssl_request,
};
pub use response::{
    AuthMoreData, AuthSwitchRequest, EofPacket, ErrorPacket, LocalInfileRequest, OkPacket,
    PreparedStatementOk, decode_auth_more_data, decode_auth_switch_request, decode_column_count,
    decode_eof_packet, decode_error_packet, decode_local_infile_request, decode_ok_packet,
    decode_prepare_ok,
};
pub use row::{BinaryRow, BinaryRowIter, TextRow, TextRowIter};
pub use wire::{MAX_PACKET_PAYLOAD, capability, status};
