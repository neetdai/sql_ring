//! Packet framing and client-command encoding tests.

mod support;

use ring_orm_mysql::Error;
use ring_orm_mysql::proto::*;
use support::{decode_one, packet};

#[test]
fn decodes_packet_and_leaves_trailing_packets() {
    let mut wire = packet(3, b"abc");
    wire.extend_from_slice(&packet(4, b"def"));

    let (first, consumed) = decode_packet(&wire).unwrap().unwrap();
    assert_eq!(consumed, 7);
    assert_eq!(first.sequence_id, 3);
    assert_eq!(first.payload, b"abc");
    assert_eq!(first.wire_len(), 7);
    assert!(!first.is_continuation());

    let (second, consumed) = decode_packet(&wire[consumed..]).unwrap().unwrap();
    assert_eq!(consumed, 7);
    assert_eq!(second.sequence_id, 4);
    assert_eq!(second.payload, b"def");
}

#[test]
fn decode_packet_waits_for_header_and_body() {
    assert!(decode_packet(&[]).unwrap().is_none());
    assert!(decode_packet(&[1]).unwrap().is_none());
    assert!(decode_packet(&[1, 0, 0]).unwrap().is_none());

    // Header declares five payload bytes, but none arrived yet.
    assert!(decode_packet(&[5, 0, 0, 1]).unwrap().is_none());

    // Header declares five bytes; only two payload bytes arrived.
    assert!(decode_packet(&[5, 0, 0, 1, b'a', b'b']).unwrap().is_none());
}

#[test]
fn decodes_empty_payload_packet() {
    let wire = packet(9, b"");
    let (packet, consumed) = decode_packet(&wire).unwrap().unwrap();
    assert_eq!(consumed, 4);
    assert_eq!(packet.sequence_id, 9);
    assert!(packet.payload.is_empty());
    assert_eq!(packet.wire_len(), 4);
}

#[test]
fn encodes_packet_header_in_little_endian() {
    let mut out = Vec::new();
    encode_packet(&mut out, 7, b"abc").unwrap();
    assert_eq!(out, [3, 0, 0, 7, b'a', b'b', b'c']);

    out.clear();
    let payload = vec![0u8; 0x010203];
    encode_packet(&mut out, 9, &payload).unwrap();
    assert_eq!(out.get(..4), Some([0x03, 0x02, 0x01, 0x09].as_slice()));
    assert_eq!(out.len(), 4 + 0x010203);
}

#[test]
fn encodes_packet_restores_buffer_when_payload_is_too_large() {
    let mut out = vec![0xAA, 0xBB];
    let payload = vec![0u8; MAX_PACKET_PAYLOAD];
    let error = encode_packet(&mut out, 0, &payload).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(_)),
        "unexpected error: {error}"
    );
    assert_eq!(out, vec![0xAA, 0xBB]);
}

#[test]
fn encodes_query_ping_quit_and_init_db() {
    let mut out = Vec::new();
    encode_query(&mut out, 0, "SELECT 1").unwrap();
    assert_eq!(out, packet(0, b"\x03SELECT 1"));

    out.clear();
    encode_ping(&mut out, 2).unwrap();
    assert_eq!(out, packet(2, &[0x0E]));

    out.clear();
    encode_quit(&mut out, 0).unwrap();
    assert_eq!(out, packet(0, &[0x01]));

    out.clear();
    encode_init_db(&mut out, 0, "app").unwrap();
    assert_eq!(out, packet(0, b"\x02app"));
}

#[test]
fn encodes_statement_management_commands() {
    let mut out = Vec::new();
    encode_stmt_prepare(&mut out, 0, "SELECT ?").unwrap();
    assert_eq!(out, packet(0, b"\x16SELECT ?"));

    out.clear();
    encode_stmt_close(&mut out, 0, 42).unwrap();
    let mut expected = vec![0x19];
    expected.extend_from_slice(&42u32.to_le_bytes());
    assert_eq!(out, packet(0, &expected));

    out.clear();
    encode_stmt_reset(&mut out, 3, 42).unwrap();
    let mut expected = vec![0x1A];
    expected.extend_from_slice(&42u32.to_le_bytes());
    assert_eq!(out, packet(3, &expected));
}

#[test]
fn encodes_stmt_execute_with_null_and_typed_parameters() {
    let value = 7i32.to_le_bytes();
    let big = 9_000_000_000u64.to_le_bytes();
    let params = [
        StatementParam {
            param_type: ColumnType::Long,
            unsigned: false,
            value: Some(&value),
        },
        StatementParam {
            param_type: ColumnType::VarString,
            unsigned: false,
            value: None,
        },
        StatementParam {
            param_type: ColumnType::LongLong,
            unsigned: true,
            value: Some(&big),
        },
    ];

    let mut out = Vec::new();
    encode_stmt_execute(&mut out, 0, 1, &params, true).unwrap();

    let mut payload = Vec::new();
    payload.push(0x17);
    payload.extend_from_slice(&1u32.to_le_bytes()); // statement id
    payload.push(0); // flags
    payload.extend_from_slice(&1u32.to_le_bytes()); // iteration count
    payload.push(0x08); // NULL bit for parameter index 1 (bit 3)
    payload.push(1); // new_params_bound_flag
    payload.extend_from_slice(&[0x03, 0x00, 0xFD, 0x00, 0x08, 0x80]);
    payload.extend_from_slice(&value);
    payload.extend_from_slice(&big);

    assert_eq!(out, packet(0, &payload));
}

#[test]
fn encodes_stmt_execute_without_parameters() {
    let mut out = Vec::new();
    encode_stmt_execute(&mut out, 0, 7, &[], true).unwrap();

    let mut payload = vec![0x17];
    payload.extend_from_slice(&7u32.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&1u32.to_le_bytes());

    assert_eq!(out, packet(0, &payload));
}

#[test]
fn stmt_execute_can_reuse_previously_bound_types() {
    let value = 7i32.to_le_bytes();
    let params = [StatementParam {
        param_type: ColumnType::Long,
        unsigned: false,
        value: Some(&value),
    }];

    let mut out = Vec::new();
    encode_stmt_execute(&mut out, 0, 9, &params, false).unwrap();

    let mut payload = vec![0x17];
    payload.extend_from_slice(&9u32.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.push(0); // NULL bitmap
    payload.push(0); // new_params_bound_flag: types omitted
    payload.extend_from_slice(&value);

    assert_eq!(out, packet(0, &payload));
}

#[test]
fn stmt_execute_null_bitmap_uses_two_byte_bitmap_for_seven_parameters() {
    let params: Vec<StatementParam<'_>> = (0..7)
        .map(|_| StatementParam {
            param_type: ColumnType::VarString,
            unsigned: false,
            value: None,
        })
        .collect();

    let mut out = Vec::new();
    encode_stmt_execute(&mut out, 0, 2, &params, true).unwrap();

    let mut payload = vec![0x17];
    payload.extend_from_slice(&2u32.to_le_bytes());
    payload.push(0);
    payload.extend_from_slice(&1u32.to_le_bytes());
    // Bits 2..=8 are set: 0b1111_1100 in byte 0, bit 0 in byte 1.
    payload.extend_from_slice(&[0xFC, 0x01]);
    payload.push(1);
    for _ in 0..7 {
        payload.extend_from_slice(&[0xFD, 0x00]);
    }

    assert_eq!(out, packet(0, &payload));
}

#[test]
fn stmt_execute_rejects_wrong_fixed_width_and_restores_buffer() {
    let short = [0u8; 2];
    let params = [StatementParam {
        param_type: ColumnType::Long,
        unsigned: false,
        value: Some(&short),
    }];

    let mut out = vec![0xAA, 0xBB];
    let error = encode_stmt_execute(&mut out, 0, 1, &params, true).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(_)),
        "unexpected error: {error}"
    );
    assert_eq!(out, vec![0xAA, 0xBB]);
}

#[test]
fn stmt_execute_rejects_a_value_for_null_type() {
    let value = [0u8];
    let params = [StatementParam {
        param_type: ColumnType::Null,
        unsigned: false,
        value: Some(&value),
    }];

    let mut out = vec![0xAA];
    let error = encode_stmt_execute(&mut out, 0, 1, &params, true).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(_)),
        "unexpected error: {error}"
    );
    assert_eq!(out, vec![0xAA]);
}

#[test]
fn decodes_a_command_packet_produced_by_an_encoder() {
    let mut wire = Vec::new();
    encode_query(&mut wire, 0, "SELECT 1").unwrap();
    let payload = decode_one(&wire);
    assert_eq!(payload.payload, b"\x03SELECT 1");
}
