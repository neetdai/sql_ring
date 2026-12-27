//! Text and binary result-set row decoding tests.

mod support;

use ring_orm_mysql::proto::*;
use support::{push_lenenc_bytes, text_row_payload};

#[test]
fn decodes_text_row_with_nulls_and_empty_values() {
    let payload = text_row_payload(&[Some(b"alpha"), None, Some(b""), Some(b"7")]);

    let row = TextRow::parse(&payload).unwrap();
    assert_eq!(row.len(), 4);
    assert!(!row.is_empty());

    let values: Vec<_> = row.iter().collect();
    assert_eq!(
        values,
        vec![
            Some(b"alpha".as_slice()),
            None,
            Some(b"".as_slice()),
            Some(b"7".as_slice()),
        ]
    );
    assert_eq!(row.get(0), Some(Some(b"alpha".as_slice())));
    assert_eq!(row.get(1), Some(None));
    assert_eq!(row.get(4), None);
}

#[test]
fn text_row_rejects_truncated_values() {
    assert!(TextRow::parse(&[5, b'a', b'b']).is_err());
}

#[test]
fn decodes_binary_row_with_numeric_string_and_null_values() {
    let types = [
        ColumnType::Tiny,
        ColumnType::Short,
        ColumnType::Long,
        ColumnType::LongLong,
        ColumnType::Float,
        ColumnType::Double,
        ColumnType::VarString,
        ColumnType::Blob,
        ColumnType::Null,
    ];

    let tiny = 7u8.to_le_bytes();
    let short = 300u16.to_le_bytes();
    let long = (-5i32).to_le_bytes();
    let longlong = 9_000_000_000u64.to_le_bytes();
    let float = 1.5f32.to_le_bytes();
    let double = 2.5f64.to_le_bytes();

    let mut payload = vec![0x00];
    // Nine columns need a two-byte NULL bitmap. Column 8 is NULL: bit 8 + 2
    // lands in byte 1, bit 2.
    payload.extend_from_slice(&[0x00, 0x04]);
    payload.push(tiny[0]);
    payload.extend_from_slice(&short);
    payload.extend_from_slice(&long);
    payload.extend_from_slice(&longlong);
    payload.extend_from_slice(&float);
    payload.extend_from_slice(&double);
    push_lenenc_bytes(&mut payload, b"hello");
    push_lenenc_bytes(&mut payload, &[0xDE, 0xAD]);

    let row = BinaryRow::parse(&payload, &types).unwrap();
    assert_eq!(row.len(), 9);
    assert!(!row.is_empty());

    let values: Vec<_> = row.iter().collect();
    let expected = vec![
        Some(tiny.as_slice()),
        Some(short.as_slice()),
        Some(long.as_slice()),
        Some(longlong.as_slice()),
        Some(float.as_slice()),
        Some(double.as_slice()),
        Some(b"hello".as_slice()),
        Some(&[0xDEu8, 0xAD][..]),
        None,
    ];
    assert_eq!(values, expected);
    assert_eq!(row.get(0), Some(Some(tiny.as_slice())));
    assert_eq!(row.get(8), Some(None));
    assert_eq!(row.get(9), None);
}

#[test]
fn binary_row_rejects_truncated_trailing_and_malformed_payloads() {
    let types = [ColumnType::Long];

    assert!(BinaryRow::parse(&[0x00, 0x00, 0, 0], &types).is_err());
    assert!(BinaryRow::parse(&[0x00, 0x00, 1, 0, 0, 0, 0x99], &types).is_err());
    assert!(BinaryRow::parse(&[0x01, 0x00, 1, 0, 0, 0], &types).is_err());
    assert!(BinaryRow::parse(&[0x00], &types).is_err());
}

#[test]
fn binary_row_rejects_unknown_and_unsupported_types() {
    assert!(BinaryRow::parse(&[0x00, 0x00], &[ColumnType::Other(0x42)]).is_err());
    assert!(BinaryRow::parse(&[0x00, 0x00], &[ColumnType::TypedArray]).is_err());
}

#[test]
fn binary_row_rejects_a_truncated_bitmap_for_many_columns() {
    let types = [ColumnType::Tiny; 9];
    // Header plus one bitmap byte; nine columns require two.
    assert!(BinaryRow::parse(&[0x00, 0x00], &types).is_err());
}
