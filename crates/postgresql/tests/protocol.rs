//! Integration tests for the hand-written PostgreSQL protocol layer.
//!
//! These tests exercise only the public API and never touch a socket or a
//! real database: every stream is built from recorded-style bytes in memory.

use ring_orm_postgresql::Error;
use ring_orm_postgresql::proto::*;

/// Builds a backend frame with a correct length header.
fn frame(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut wire = Vec::with_capacity(body.len() + 5);
    wire.push(tag);
    let length = u32::try_from(body.len() + 4).expect("test message fits in u32");
    wire.extend_from_slice(&length.to_be_bytes());
    wire.extend_from_slice(body);
    wire
}

/// Decodes exactly one message and asserts the whole buffer was consumed.
fn decode_one(wire: &[u8]) -> BackendMessage<'_> {
    let (message, consumed) = decode_backend_message(wire)
        .expect("test wire bytes are valid")
        .expect("test wire bytes contain one complete message");
    assert_eq!(consumed, wire.len());
    message
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_i16(out: &mut Vec<u8>, value: i16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn push_i32(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn assert_frontend(encoded: &[u8], tag: u8, body: &[u8]) {
    let mut expected = Vec::with_capacity(body.len() + 5);
    expected.push(tag);
    let length = u32::try_from(body.len() + 4).expect("test message fits in u32");
    expected.extend_from_slice(&length.to_be_bytes());
    expected.extend_from_slice(body);
    assert_eq!(encoded, expected.as_slice());
}

// ---------------------------------------------------------------------------
// Decoding: authentication and connection setup
// ---------------------------------------------------------------------------

#[test]
fn decodes_authentication_ok() {
    let wire = frame(b'R', &0i32.to_be_bytes());
    assert_eq!(
        decode_one(&wire),
        BackendMessage::Authentication(Authentication::Ok)
    );
}

#[test]
fn decodes_cleartext_password_request() {
    let wire = frame(b'R', &3i32.to_be_bytes());
    assert_eq!(
        decode_one(&wire),
        BackendMessage::Authentication(Authentication::CleartextPassword)
    );
}

#[test]
fn decodes_md5_salt() {
    let salt = [0xDE, 0xAD, 0xBE, 0xEF];
    let mut body = 5i32.to_be_bytes().to_vec();
    body.extend_from_slice(&salt);
    let wire = frame(b'R', &body);
    assert_eq!(
        decode_one(&wire),
        BackendMessage::Authentication(Authentication::Md5Password { salt })
    );
}

#[test]
fn decodes_sasl_mechanism_list() {
    let mut body = 10i32.to_be_bytes().to_vec();
    body.extend_from_slice(b"SCRAM-SHA-256\0");
    body.extend_from_slice(b"SCRAM-SHA-256-PLUS\0");
    body.push(0);
    let wire = frame(b'R', &body);

    match decode_one(&wire) {
        BackendMessage::Authentication(Authentication::Sasl(mechanisms)) => {
            assert_eq!(
                mechanisms.iter().collect::<Vec<_>>(),
                vec!["SCRAM-SHA-256", "SCRAM-SHA-256-PLUS"]
            );
            assert!(!mechanisms.is_empty());
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

#[test]
fn decodes_empty_sasl_mechanism_list() {
    let mut body = 10i32.to_be_bytes().to_vec();
    body.push(0);
    let wire = frame(b'R', &body);
    match decode_one(&wire) {
        BackendMessage::Authentication(Authentication::Sasl(mechanisms)) => {
            assert!(mechanisms.is_empty());
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

#[test]
fn preserves_unknown_authentication_codes() {
    let mut body = 99i32.to_be_bytes().to_vec();
    body.extend_from_slice(b"opaque");
    let wire = frame(b'R', &body);
    assert_eq!(
        decode_one(&wire),
        BackendMessage::Authentication(Authentication::Other {
            code: 99,
            data: b"opaque",
        })
    );
}

#[test]
fn decodes_backend_key_data() {
    let mut body = Vec::new();
    push_i32(&mut body, 4242);
    push_i32(&mut body, 7);
    let wire = frame(b'K', &body);
    assert_eq!(
        decode_one(&wire),
        BackendMessage::BackendKeyData {
            process_id: 4242,
            secret_key: 7,
        }
    );
}

#[test]
fn decodes_all_ready_for_query_statuses() {
    for (wire_byte, expected) in [
        (b'I', TransactionStatus::Idle),
        (b'T', TransactionStatus::InTransaction),
        (b'E', TransactionStatus::FailedTransaction),
    ] {
        let wire = frame(b'Z', &[wire_byte]);
        assert_eq!(decode_one(&wire), BackendMessage::ReadyForQuery(expected));
    }
}

#[test]
fn rejects_invalid_transaction_status() {
    let wire = frame(b'Z', b"X");
    let error = decode_backend_message(&wire).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("transaction status")),
        "unexpected error: {error}"
    );
}

// ---------------------------------------------------------------------------
// Decoding: result set messages
// ---------------------------------------------------------------------------

#[test]
fn decodes_row_description() {
    let mut body = Vec::new();
    push_u16(&mut body, 2);

    // Column 1: id int4, text format.
    body.extend_from_slice(b"id\0");
    body.extend_from_slice(&0u32.to_be_bytes());
    push_i16(&mut body, 1);
    body.extend_from_slice(&23u32.to_be_bytes());
    push_i16(&mut body, 4);
    push_i32(&mut body, -1);
    push_i16(&mut body, 0);

    // Column 2: name text, binary format.
    body.extend_from_slice(b"name\0");
    body.extend_from_slice(&1259u32.to_be_bytes());
    push_i16(&mut body, 2);
    body.extend_from_slice(&25u32.to_be_bytes());
    push_i16(&mut body, -1);
    push_i32(&mut body, -1);
    push_i16(&mut body, 1);

    let wire = frame(b'T', &body);
    match decode_one(&wire) {
        BackendMessage::RowDescription(description) => {
            assert_eq!(description.len(), 2);
            let fields: Vec<_> = description.iter().collect();
            assert_eq!(
                fields[0],
                FieldDescription {
                    name: "id",
                    table_oid: 0,
                    column_id: 1,
                    type_oid: 23,
                    type_size: 4,
                    type_modifier: -1,
                    format: FormatCode::Text,
                }
            );
            assert_eq!(fields[1].name, "name");
            assert_eq!(fields[1].table_oid, 1259);
            assert_eq!(fields[1].column_id, 2);
            assert_eq!(fields[1].type_oid, 25);
            assert_eq!(fields[1].type_size, -1);
            assert_eq!(fields[1].format, FormatCode::Binary);
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

#[test]
fn row_description_rejects_an_invalid_format_code() {
    let mut body = Vec::new();
    push_u16(&mut body, 1);
    body.extend_from_slice(b"id\0");
    body.extend_from_slice(&0u32.to_be_bytes());
    push_i16(&mut body, 0);
    body.extend_from_slice(&23u32.to_be_bytes());
    push_i16(&mut body, 4);
    push_i32(&mut body, -1);
    push_i16(&mut body, 2);

    let wire = frame(b'T', &body);
    let error = decode_backend_message(&wire).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("format code")),
        "unexpected error: {error}"
    );
}

#[test]
fn decodes_data_row_with_null_and_empty_values() {
    let mut body = Vec::new();
    push_u16(&mut body, 3);
    push_i32(&mut body, 1);
    body.push(b'a');
    push_i32(&mut body, 0);
    push_i32(&mut body, -1);

    let wire = frame(b'D', &body);
    match decode_one(&wire) {
        BackendMessage::DataRow(row) => {
            assert_eq!(row.len(), 3);
            assert!(!row.is_empty());
            let values: Vec<Option<&[u8]>> = row.iter().collect();
            assert_eq!(values, vec![Some(&b"a"[..]), Some(&b""[..]), None]);
            assert_eq!(row.get(0), Some(Some(&b"a"[..])));
            assert_eq!(row.get(1), Some(Some(&b""[..])));
            assert_eq!(row.get(2), Some(None));
            assert_eq!(row.get(3), None);
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

#[test]
fn data_row_rejects_negative_lengths_other_than_null() {
    let mut body = Vec::new();
    push_u16(&mut body, 1);
    push_i32(&mut body, -2);
    let wire = frame(b'D', &body);
    assert!(decode_backend_message(&wire).is_err());
}

#[test]
fn data_row_rejects_trailing_bytes() {
    let mut body = Vec::new();
    push_u16(&mut body, 0);
    body.push(0);
    let wire = frame(b'D', &body);
    assert!(decode_backend_message(&wire).is_err());
}

#[test]
fn decodes_command_complete_and_parameter_status() {
    let wire = frame(b'C', b"SELECT 1\0");
    assert_eq!(
        decode_one(&wire),
        BackendMessage::CommandComplete("SELECT 1")
    );

    let wire = frame(b'S', b"client_encoding\0UTF8\0");
    assert_eq!(
        decode_one(&wire),
        BackendMessage::ParameterStatus {
            name: "client_encoding",
            value: "UTF8",
        }
    );
}

#[test]
fn decodes_notification() {
    let mut body = Vec::new();
    push_i32(&mut body, 9);
    body.extend_from_slice(b"jobs\0");
    body.extend_from_slice(b"done\0");
    let wire = frame(b'A', &body);
    assert_eq!(
        decode_one(&wire),
        BackendMessage::NotificationResponse {
            process_id: 9,
            channel: "jobs",
            payload: "done",
        }
    );
}

#[test]
fn decodes_error_response_fields() {
    let mut body = Vec::new();
    body.push(b'S');
    body.extend_from_slice(b"ERROR\0");
    body.push(b'C');
    body.extend_from_slice(b"23505\0");
    body.push(b'M');
    body.extend_from_slice(b"duplicate key\0");
    body.push(0);

    let wire = frame(b'E', &body);
    match decode_one(&wire) {
        BackendMessage::ErrorResponse(fields) => {
            assert_eq!(fields.severity(), Some("ERROR"));
            assert_eq!(fields.sqlstate(), Some("23505"));
            assert_eq!(fields.message(), Some("duplicate key"));
            assert_eq!(fields.get(DiagnosticFields::DETAIL), None);
            assert_eq!(fields.iter().count(), 3);
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

#[test]
fn error_response_requires_a_terminator() {
    let mut body = Vec::new();
    body.push(b'S');
    body.extend_from_slice(b"ERROR\0");
    let wire = frame(b'E', &body);
    assert!(decode_backend_message(&wire).is_err());
}

#[test]
fn decodes_parameter_description() {
    let mut body = Vec::new();
    push_u16(&mut body, 2);
    body.extend_from_slice(&23u32.to_be_bytes());
    body.extend_from_slice(&25u32.to_be_bytes());
    let wire = frame(b't', &body);

    match decode_one(&wire) {
        BackendMessage::ParameterDescription(description) => {
            assert_eq!(description.len(), 2);
            assert!(!description.is_empty());
            assert_eq!(description.iter().collect::<Vec<_>>(), vec![23, 25]);
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

#[test]
fn parameter_description_rejects_a_short_oid_array() {
    let mut body = Vec::new();
    push_u16(&mut body, 2);
    body.extend_from_slice(&23u32.to_be_bytes());
    let wire = frame(b't', &body);
    assert!(decode_backend_message(&wire).is_err());
}

// ---------------------------------------------------------------------------
// Decoding: COPY, function calls, protocol negotiation
// ---------------------------------------------------------------------------

#[test]
fn decodes_copy_out_response() {
    let mut body = vec![1u8]; // overall format: binary
    push_u16(&mut body, 2);
    push_i16(&mut body, 0);
    push_i16(&mut body, 1);
    let wire = frame(b'H', &body);

    match decode_one(&wire) {
        BackendMessage::CopyOutResponse(response) => {
            assert_eq!(response.overall_format(), FormatCode::Binary);
            assert_eq!(response.len(), 2);
            assert_eq!(
                response.column_formats().collect::<Vec<_>>(),
                vec![FormatCode::Text, FormatCode::Binary]
            );
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

#[test]
fn copy_response_rejects_an_invalid_column_format() {
    let mut body = vec![0u8];
    push_u16(&mut body, 1);
    push_i16(&mut body, 7);
    let wire = frame(b'G', &body);
    assert!(decode_backend_message(&wire).is_err());
}

#[test]
fn decodes_function_call_response() {
    let wire = frame(b'V', &(-1i32).to_be_bytes());
    assert_eq!(
        decode_one(&wire),
        BackendMessage::FunctionCallResponse(None)
    );

    let mut body = 2i32.to_be_bytes().to_vec();
    body.extend_from_slice(b"hi");
    let wire = frame(b'V', &body);
    assert_eq!(
        decode_one(&wire),
        BackendMessage::FunctionCallResponse(Some(b"hi"))
    );
}

#[test]
fn decodes_negotiate_protocol_version() {
    let mut body = Vec::new();
    push_i32(&mut body, 0);
    push_i32(&mut body, 2);
    body.extend_from_slice(b"foo.bar\0");
    body.extend_from_slice(b"baz\0");
    let wire = frame(b'v', &body);

    match decode_one(&wire) {
        BackendMessage::NegotiateProtocolVersion(negotiated) => {
            assert_eq!(negotiated.newest_minor_version(), 0);
            assert_eq!(negotiated.unsupported_option_count(), 2);
            assert_eq!(
                negotiated.unsupported_options().collect::<Vec<_>>(),
                vec!["foo.bar", "baz"]
            );
        }
        other => panic!("unexpected message: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Decoding: framing edge cases
// ---------------------------------------------------------------------------

#[test]
fn decodes_all_empty_body_messages() {
    for &tag in b"123Incs" {
        let wire = frame(tag, &[]);
        let message = decode_one(&wire);
        match tag {
            b'1' => assert_eq!(message, BackendMessage::ParseComplete),
            b'2' => assert_eq!(message, BackendMessage::BindComplete),
            b'3' => assert_eq!(message, BackendMessage::CloseComplete),
            b'I' => assert_eq!(message, BackendMessage::EmptyQueryResponse),
            b'n' => assert_eq!(message, BackendMessage::NoData),
            b'c' => assert_eq!(message, BackendMessage::CopyDone),
            b's' => assert_eq!(message, BackendMessage::PortalSuspended),
            other => panic!("unexpected tag {other:#x}"),
        }
    }
}

#[test]
fn rejects_body_bytes_on_fixed_shape_messages() {
    let wire = frame(b'1', &[0]);
    let error = decode_backend_message(&wire).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("trailing")),
        "unexpected error: {error}"
    );
}

#[test]
fn rejects_unknown_backend_tags() {
    let wire = frame(b'?', &[]);
    let error = decode_backend_message(&wire).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("unknown backend message tag")),
        "unexpected error: {error}"
    );
}

#[test]
fn rejects_malformed_bodies_in_complete_frames() {
    // BackendKeyData must contain two Int32 values.
    let wire = frame(b'K', &[0, 0, 0, 1]);
    assert!(decode_backend_message(&wire).is_err());
}

#[test]
fn waits_for_incomplete_messages() {
    // Header declares 9 bytes total; only six are present.
    let wire = [b'K', 0, 0, 0, 8, 0];
    assert!(decode_backend_message(&wire).unwrap().is_none());
}

#[test]
fn parse_accepts_a_frame_from_decode_backend_frame() {
    let wire = frame(b'Z', b"T");
    let frame = decode_backend_frame(&wire).unwrap().unwrap();
    assert_eq!(
        BackendMessage::parse(frame).unwrap(),
        BackendMessage::ReadyForQuery(TransactionStatus::InTransaction)
    );
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

#[test]
fn encodes_ssl_and_cancel_requests() {
    let mut out = Vec::new();
    encode_ssl_request(&mut out);
    assert_eq!(out, vec![0, 0, 0, 8, 0x04, 0xD2, 0x16, 0x2F]);

    out.clear();
    encode_cancel_request(&mut out, 42, 7);
    assert_eq!(
        out,
        vec![0, 0, 0, 16, 0x04, 0xD2, 0x16, 0x2E, 0, 0, 0, 42, 0, 0, 0, 7]
    );
}

#[test]
fn encodes_startup_parameters_in_order() {
    let mut out = Vec::new();
    encode_startup(&mut out, &[("user", "u"), ("database", "db")]).unwrap();

    let mut body = vec![0, 3, 0, 0];
    body.extend_from_slice(b"user\0u\0database\0db\0");
    body.push(0);

    let mut expected = Vec::new();
    push_i32(&mut expected, i32::try_from(body.len() + 4).unwrap());
    expected.extend_from_slice(&body);

    assert_eq!(out, expected);
}

#[test]
fn encodes_query_and_terminate() {
    let mut out = Vec::new();
    encode_query(&mut out, "SELECT 1").unwrap();
    assert_frontend(&out, b'Q', b"SELECT 1\0");

    out.clear();
    encode_terminate(&mut out);
    assert_eq!(out, vec![b'X', 0, 0, 0, 4]);
}

#[test]
fn encodes_parse() {
    let mut out = Vec::new();
    encode_parse(&mut out, "s1", "SELECT $1::int", &[23u32]).unwrap();

    let mut body = Vec::new();
    body.extend_from_slice(b"s1\0SELECT $1::int\0");
    push_i16(&mut body, 1);
    body.extend_from_slice(&23u32.to_be_bytes());
    assert_frontend(&out, b'P', &body);
}

#[test]
fn encodes_bind_with_null_and_result_formats() {
    let mut out = Vec::new();
    encode_bind(
        &mut out,
        "",
        "s1",
        &[FormatCode::Text],
        &[None, Some(b"42")],
        &[FormatCode::Text, FormatCode::Binary],
    )
    .unwrap();

    let mut body = Vec::new();
    body.extend_from_slice(b"\0s1\0");
    push_i16(&mut body, 1);
    push_i16(&mut body, 0);
    push_i16(&mut body, 2);
    push_i32(&mut body, -1);
    push_i32(&mut body, 2);
    body.extend_from_slice(b"42");
    push_i16(&mut body, 2);
    push_i16(&mut body, 0);
    push_i16(&mut body, 1);
    assert_frontend(&out, b'B', &body);
}

#[test]
fn bind_one_format_applies_to_every_parameter() {
    let mut out = Vec::new();
    encode_bind(
        &mut out,
        "",
        "",
        &[FormatCode::Text],
        &[None, Some(b"")],
        &[],
    )
    .unwrap();
    assert_eq!(out[0], b'B');
}

#[test]
fn rejects_mismatched_bind_parameter_format_count() {
    let mut out = vec![0xAA];
    let result = encode_bind(
        &mut out,
        "",
        "",
        &[FormatCode::Text, FormatCode::Binary],
        &[None],
        &[],
    );
    assert!(result.is_err());
    assert_eq!(out, vec![0xAA]);
}

#[test]
fn encodes_describe_execute_and_close() {
    let mut out = Vec::new();
    encode_describe(&mut out, StatementOrPortal::Statement, "s1").unwrap();
    assert_frontend(&out, b'D', b"Ss1\0");

    out.clear();
    encode_execute(&mut out, "p1", 0).unwrap();
    let mut body = b"p1\0".to_vec();
    push_i32(&mut body, 0);
    assert_frontend(&out, b'E', &body);

    out.clear();
    encode_close(&mut out, StatementOrPortal::Portal, "p1").unwrap();
    assert_frontend(&out, b'C', b"Pp1\0");
}

#[test]
fn execute_rejects_negative_max_rows() {
    let mut out = vec![0xAA];
    assert!(encode_execute(&mut out, "p1", -1).is_err());
    assert_eq!(out, vec![0xAA]);
}

#[test]
fn encodes_password_and_sasl_messages() {
    let mut out = Vec::new();
    encode_password(&mut out, "secret").unwrap();
    assert_frontend(&out, b'p', b"secret\0");

    out.clear();
    encode_sasl_initial_response(&mut out, "SCRAM-SHA-256", Some(b"n,,n=,r=abc")).unwrap();
    let mut body = b"SCRAM-SHA-256\0".to_vec();
    push_i32(&mut body, 11);
    body.extend_from_slice(b"n,,n=,r=abc");
    assert_frontend(&out, b'p', &body);

    out.clear();
    encode_sasl_initial_response(&mut out, "SCRAM-SHA-256", None).unwrap();
    let mut body = b"SCRAM-SHA-256\0".to_vec();
    push_i32(&mut body, -1);
    assert_frontend(&out, b'p', &body);

    out.clear();
    encode_sasl_response(&mut out, b"c=biws,r=abc").unwrap();
    assert_frontend(&out, b'p', b"c=biws,r=abc");
}

#[test]
fn encodes_copy_messages() {
    let mut out = Vec::new();
    encode_copy_data(&mut out, b"abc").unwrap();
    assert_frontend(&out, b'd', b"abc");

    out.clear();
    encode_copy_data(&mut out, b"").unwrap();
    assert_frontend(&out, b'd', b"");

    out.clear();
    encode_copy_done(&mut out);
    assert_eq!(out, vec![b'c', 0, 0, 0, 4]);

    out.clear();
    encode_copy_fail(&mut out, "abort").unwrap();
    assert_frontend(&out, b'f', b"abort\0");
}

#[test]
fn encodes_fixed_size_messages() {
    let mut out = Vec::new();
    encode_sync(&mut out);
    assert_eq!(out, vec![b'S', 0, 0, 0, 4]);

    out.clear();
    encode_flush(&mut out);
    assert_eq!(out, vec![b'H', 0, 0, 0, 4]);
}

#[test]
fn failed_encode_restores_the_buffer() {
    let mut out = vec![0xAA, 0xBB];
    assert!(encode_query(&mut out, "bad\0sql").is_err());
    assert_eq!(out, vec![0xAA, 0xBB]);

    let mut out = vec![0xAA];
    assert!(encode_password(&mut out, "bad\0password").is_err());
    assert_eq!(out, vec![0xAA]);
}

#[test]
fn startup_rejects_empty_and_nul_containing_parameters() {
    let mut out = vec![0xAA];
    assert!(encode_startup(&mut out, &[("", "value")]).is_err());
    assert_eq!(out, vec![0xAA]);

    let mut out = vec![0xAA];
    assert!(encode_startup(&mut out, &[("user", "bad\0value")]).is_err());
    assert_eq!(out, vec![0xAA]);
}
