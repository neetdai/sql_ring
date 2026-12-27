//! Builders for recorded-style MySQL wire bytes used by the protocol tests.
//!
//! The tests exercise only the public protocol API and never open a socket or
//! contact a database: every server response is assembled from these helpers.

#![allow(dead_code)]

use ring_orm_mysql::proto::{Packet, decode_packet};

/// Builds one packet with a correct four-byte header.
pub fn packet(sequence_id: u8, payload: &[u8]) -> Vec<u8> {
    let mut wire = Vec::with_capacity(payload.len() + 4);
    let payload_len = u32::try_from(payload.len()).expect("test payload fits in u32");
    let [len0, len1, len2, _] = payload_len.to_le_bytes();
    wire.extend_from_slice(&[len0, len1, len2, sequence_id]);
    wire.extend_from_slice(payload);
    wire
}

/// Decodes exactly one packet and asserts the whole buffer was consumed.
pub fn decode_one(wire: &[u8]) -> Packet<'_> {
    let (packet, consumed) = decode_packet(wire)
        .expect("test wire bytes are valid")
        .expect("test wire bytes contain one complete packet");
    assert_eq!(consumed, wire.len());
    packet
}

/// Appends a length-encoded integer using the test's own encoder.
pub fn push_lenenc_int(out: &mut Vec<u8>, value: u64) {
    match value {
        0..=0xFA => out.push(u8::try_from(value).expect("tiny length-encoded integer")),
        0xFB..=0xFFFF => {
            out.push(0xFC);
            let value = u16::try_from(value).expect("u16 length-encoded integer");
            out.extend_from_slice(&value.to_le_bytes());
        }
        0x1_0000..=0x00FF_FFFF => {
            out.push(0xFD);
            let value = u32::try_from(value).expect("u24 length-encoded integer");
            let [b0, b1, b2, _] = value.to_le_bytes();
            out.extend_from_slice(&[b0, b1, b2]);
        }
        _ => {
            out.push(0xFE);
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
}

/// Appends a length-encoded byte string.
pub fn push_lenenc_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    push_lenenc_int(
        out,
        u64::try_from(bytes.len()).expect("test string fits in u64"),
    );
    out.extend_from_slice(bytes);
}

/// Builds a `HandshakeV10` payload with fixed server metadata.
///
/// `part2` is written verbatim; callers that model the common 21-byte auth
/// data include the trailing NUL themselves.
pub fn handshake_payload(
    capabilities: u32,
    auth_plugin: Option<&str>,
    auth_plugin_data_len: u8,
    part2: &[u8],
) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.push(10);
    payload.extend_from_slice(b"8.0.36\0");
    payload.extend_from_slice(&42u32.to_le_bytes());
    payload.extend_from_slice(b"12345678");
    payload.push(0); // filler

    let lower = u16::try_from(capabilities & 0xFFFF).expect("lower capabilities fit in u16");
    let upper = u16::try_from(capabilities >> 16).expect("upper capabilities fit in u16");
    payload.extend_from_slice(&lower.to_le_bytes());
    payload.push(45); // utf8mb4_general_ci
    payload.extend_from_slice(&0x0002u16.to_le_bytes()); // autocommit
    payload.extend_from_slice(&upper.to_le_bytes());
    payload.push(auth_plugin_data_len);
    payload.extend_from_slice(&[0; 10]); // reserved
    payload.extend_from_slice(part2);
    if let Some(plugin) = auth_plugin {
        payload.extend_from_slice(plugin.as_bytes());
        payload.push(0);
    }
    payload
}

/// Builds a `ColumnDefinition41` payload with fixed catalog/schema/table names.
pub fn column_definition_payload(
    name: &str,
    type_code: u8,
    flags: u16,
    fixed_marker: u8,
    filler: [u8; 2],
) -> Vec<u8> {
    let mut payload = Vec::new();
    for field in ["def", "app", "users", "users", name, name] {
        push_lenenc_bytes(&mut payload, field.as_bytes());
    }
    payload.push(fixed_marker);
    payload.extend_from_slice(&33u16.to_le_bytes()); // utf8_general_ci
    payload.extend_from_slice(&11u32.to_le_bytes());
    payload.push(type_code);
    payload.extend_from_slice(&flags.to_le_bytes());
    payload.push(0); // decimals
    payload.extend_from_slice(&filler);
    payload
}

/// Builds a text-protocol row payload (`0xFB` for NULL).
pub fn text_row_payload(values: &[Option<&[u8]>]) -> Vec<u8> {
    let mut payload = Vec::new();
    for value in values {
        match value {
            Some(bytes) => push_lenenc_bytes(&mut payload, bytes),
            None => payload.push(0xFB),
        }
    }
    payload
}
