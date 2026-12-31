//! Database header, varint, and record format tests.

mod support;

use ring_orm_sqlite::proto::{MAX_VARINT_BYTES, Record, TextEncoding, Value, decode_varint};
use support::{database_header, encode_varint, parse_header, record};

// ---------------------------------------------------------------------------
// Varints
// ---------------------------------------------------------------------------

#[test]
fn decodes_one_through_nine_byte_varints() {
    let cases: &[(u64, &[u8])] = &[
        (0, &[0x00]),
        (127, &[0x7f]),
        (128, &[0x81, 0x00]),
        (16_383, &[0xff, 0x7f]),
        (16_384, &[0x81, 0x80, 0x00]),
        (u32::MAX as u64, &[0x8f, 0xff, 0xff, 0xff, 0x7f]),
        (u64::MAX, &[0xff; MAX_VARINT_BYTES]),
    ];
    for &(expected, bytes) in cases {
        let (value, consumed) = decode_varint(bytes).expect("varint is complete");
        assert_eq!(value, expected);
        assert_eq!(consumed, bytes.len());
        assert_eq!(encode_varint(expected), bytes);
    }
}

#[test]
fn varint_leaves_trailing_bytes() {
    let (value, consumed) = decode_varint(&[0x81, 0x00, 0xAA]).expect("varint is complete");
    assert_eq!(value, 128);
    assert_eq!(consumed, 2);
}

#[test]
fn rejects_truncated_varints() {
    assert!(decode_varint(&[]).is_err());
    assert!(decode_varint(&[0x80]).is_err());
    // Eight continuation bytes need a ninth byte.
    assert!(decode_varint(&[0xff; 8]).is_err());
    // The ninth byte terminates the varint even with its high bit set.
    assert_eq!(
        decode_varint(&[0xff; 9]).expect("nine bytes are complete"),
        (u64::MAX, 9)
    );
}

// ---------------------------------------------------------------------------
// Database header
// ---------------------------------------------------------------------------

#[test]
fn parses_a_default_512_byte_page_header() {
    let header = parse_header(&database_header(512, 0));
    assert_eq!(header.page_size, 512);
    assert_eq!(header.usable_size(), 512);
    assert_eq!(header.write_version, 1);
    assert_eq!(header.read_version, 1);
    assert_eq!(header.reserved_bytes, 0);
    assert_eq!(header.schema_format, 4);
    assert_eq!(header.text_encoding, TextEncoding::Utf8);
    assert_eq!(header.change_counter, 1);
    assert_eq!(header.version_valid_for, 1);
    assert_eq!(header.sqlite_version, 3_045_000);
}

#[test]
fn decodes_page_size_encoding_and_reserved_bytes() {
    let header = parse_header(&database_header(1, 4));
    assert_eq!(header.page_size, 65_536);
    assert_eq!(header.usable_size(), 65_532);
    assert_eq!(header.reserved_bytes, 4);
}

#[test]
fn rejects_invalid_headers() {
    let valid = database_header(512, 0);
    let mutations: [fn(&mut Vec<u8>); 11] = [
        |h| h[0] = b'X',
        |h| h[16..18].copy_from_slice(&500u16.to_be_bytes()),
        |h| h[18] = 3,
        |h| h[19] = 0,
        |h| h[21] = 63,
        |h| h[22] = 31,
        |h| h[23] = 31,
        |h| h[44..48].copy_from_slice(&5u32.to_be_bytes()),
        |h| h[56..60].copy_from_slice(&4u32.to_be_bytes()),
        |h| h[80] = 1,
        |h| h[20] = 33,
    ];
    for mutate in mutations {
        let mut bytes = valid.clone();
        mutate(&mut bytes);
        let error = ring_orm_sqlite::proto::DatabaseHeader::parse(&bytes)
            .expect_err("mutated header must be rejected");
        assert!(
            matches!(error, ring_orm_sqlite::Error::Protocol(_)),
            "unexpected error {error:?}"
        );
    }
}

#[test]
fn rejects_truncated_header() {
    let header = database_header(512, 0);
    assert!(ring_orm_sqlite::proto::DatabaseHeader::parse(&header[..99]).is_err());
    assert!(ring_orm_sqlite::proto::DatabaseHeader::parse(&[]).is_err());
}

// ---------------------------------------------------------------------------
// Record format
// ---------------------------------------------------------------------------

#[test]
fn decodes_all_integer_widths_with_sign_extension() {
    let types = [0u64, 8, 9, 1, 2, 3, 4, 5, 6];
    let mut body = Vec::new();
    body.push(0xff); // -1, one byte
    body.extend_from_slice(&[0xff, 0xfe]); // -2, two bytes
    body.extend_from_slice(&[0xff, 0xff, 0xff]); // -1, three bytes
    body.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]); // -1, four bytes
    body.extend_from_slice(&[0xff; 6]); // -1, six bytes
    body.extend_from_slice(&[0xff; 8]); // -1, eight bytes

    let payload = record(&types, &body);
    let parsed = Record::parse(&payload).expect("record is valid");
    assert_eq!(parsed.len(), types.len());
    let values: Vec<Value<'_>> = parsed.iter().collect();
    assert_eq!(
        values,
        vec![
            Value::Null,
            Value::Integer(0),
            Value::Integer(1),
            Value::Integer(-1),
            Value::Integer(-2),
            Value::Integer(-1),
            Value::Integer(-1),
            Value::Integer(-1),
            Value::Integer(-1),
        ]
    );
}

#[test]
fn decodes_positive_integers_and_widths() {
    let types = [1u64, 2, 3, 4, 5, 6];
    let mut body = vec![0x01];
    body.extend_from_slice(&[0x01, 0x02]);
    body.extend_from_slice(&[0x01, 0x02, 0x03]);
    body.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]);
    body.extend_from_slice(&[0x01, 0x02, 0x03, 0x04, 0x05, 0x06]);
    body.extend_from_slice(&[0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08]);

    let payload = record(&types, &body);
    let parsed = Record::parse(&payload).expect("record is valid");
    let values: Vec<Value<'_>> = parsed.iter().collect();
    assert_eq!(
        values,
        vec![
            Value::Integer(1),
            Value::Integer(0x0102),
            Value::Integer(0x01_0203),
            Value::Integer(0x0102_0304),
            Value::Integer(0x0102_0304_0506),
            Value::Integer(0x0102_0304_0506_0708),
        ]
    );
}

#[test]
fn decodes_real_text_and_blob_values() {
    let types = [7u64, 12, 13, 14, 15, 17];
    let mut body = Vec::new();
    body.extend_from_slice(&1.5f64.to_be_bytes());
    body.push(0xab); // one-byte blob
    body.push(b'a'); // one-byte text
    body.extend_from_slice(b"hi"); // two-byte text

    let payload = record(&types, &body);
    let parsed = Record::parse(&payload).expect("record is valid");
    let values: Vec<Value<'_>> = parsed.iter().collect();
    assert_eq!(
        values,
        vec![
            Value::Real(1.5),
            Value::Blob(&[]),
            Value::Text(&[]),
            Value::Blob(&[0xab]),
            Value::Text(b"a"),
            Value::Text(b"hi"),
        ]
    );
    assert_eq!(parsed.get(4), Some(Value::Text(b"a")));
    assert_eq!(parsed.get(6), None);
}

#[test]
fn decodes_empty_record() {
    let parsed = Record::parse(&[1]).expect("a header with no serial types is valid");
    assert!(parsed.is_empty());
    assert_eq!(parsed.iter().len(), 0);
}

#[test]
fn rejects_malformed_records() {
    let records: &[&[u8]] = &[
        &[0x00],             // header size smaller than its own varint
        &[0x05, 0x01],       // header extends past the payload
        &[0x02, 0x01],       // one-byte integer but no body
        &[0x01, 0x00],       // empty header descriptions with trailing body
        &[0x02, 10],         // reserved serial type 10
        &[0x02, 11],         // reserved serial type 11
        &[0x02, 0x80],       // truncated serial type varint
        &[0x03, 0x11, 0xff], // text length says two bytes, only one given
    ];
    for payload in records {
        let result = Record::parse(payload);
        assert!(
            matches!(result, Err(ring_orm_sqlite::Error::Protocol(_))),
            "payload {payload:02x?} must be rejected, got {result:?}"
        );
    }
}
