//! Tests for OK/ERR/EOF, authentication responses, preparation metadata, and
//! column definitions.

mod support;

use ring_orm_mysql::proto::*;
use support::{column_definition_payload, push_lenenc_int};

#[test]
fn decodes_ok_packet_with_info() {
    let mut payload = vec![0x00];
    push_lenenc_int(&mut payload, 3);
    push_lenenc_int(&mut payload, 7);
    payload.extend_from_slice(&0x0002u16.to_le_bytes());
    payload.extend_from_slice(&1u16.to_le_bytes());
    payload.extend_from_slice(b"Rows matched");

    let ok = decode_ok_packet(&payload).unwrap();
    assert_eq!(ok.affected_rows, 3);
    assert_eq!(ok.last_insert_id, 7);
    assert_eq!(ok.status_flags, 0x0002);
    assert_eq!(ok.warnings, 1);
    assert_eq!(ok.info, "Rows matched");
}

#[test]
fn decodes_ok_packet_with_deprecate_eof_header() {
    // 0xfe header, affected_rows=0, last_insert_id=0, status=0, warnings=0.
    let payload = [0xFE, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00];
    let ok = decode_ok_packet(&payload).unwrap();
    assert_eq!(ok.affected_rows, 0);
    assert_eq!(ok.last_insert_id, 0);
    assert_eq!(ok.status_flags, 0);
    assert_eq!(ok.warnings, 0);
    assert!(ok.info.is_empty());
}

#[test]
fn decodes_eof_packet_and_rejects_other_shapes() {
    let payload = [0xFE, 0x01, 0x00, 0x02, 0x00];
    let eof = decode_eof_packet(&payload).unwrap();
    assert_eq!(eof.warnings, 1);
    assert_eq!(eof.status_flags, 2);

    assert!(decode_eof_packet(&[0xFE, 0, 0, 0, 0, 0]).is_err());
    assert!(decode_eof_packet(&[0x00, 0, 0, 0, 0]).is_err());
    assert!(decode_eof_packet(&[0xFE, 0, 0]).is_err());
}

#[test]
fn decodes_error_packet_with_sql_state() {
    let mut payload = vec![0xFF];
    payload.extend_from_slice(&1064u16.to_le_bytes());
    payload.push(b'#');
    payload.extend_from_slice(b"42000");
    payload.extend_from_slice(b"syntax error");

    let error = decode_error_packet(&payload).unwrap();
    assert_eq!(error.error_code, 1064);
    assert_eq!(error.sql_state, Some("42000"));
    assert_eq!(error.message, "syntax error");
}

#[test]
fn decodes_old_style_error_packet_without_sql_state() {
    let mut payload = vec![0xFF];
    payload.extend_from_slice(&1045u16.to_le_bytes());
    payload.extend_from_slice(b"Access denied");

    let error = decode_error_packet(&payload).unwrap();
    assert_eq!(error.error_code, 1045);
    assert_eq!(error.sql_state, None);
    assert_eq!(error.message, "Access denied");
}

#[test]
fn error_packet_rejects_a_truncated_sql_state() {
    let mut payload = vec![0xFF];
    payload.extend_from_slice(&1064u16.to_le_bytes());
    payload.push(b'#');
    payload.extend_from_slice(b"42");
    assert!(decode_error_packet(&payload).is_err());
}

#[test]
fn decodes_auth_switch_request() {
    let mut payload = vec![0xFE];
    payload.extend_from_slice(b"mysql_native_password\0");
    payload.extend_from_slice(b"0123456789abcdefghij");
    payload.push(0);

    let request = decode_auth_switch_request(&payload).unwrap();
    assert_eq!(request.auth_plugin_name, "mysql_native_password");
    let mut expected_data = b"0123456789abcdefghij".to_vec();
    expected_data.push(0);
    assert_eq!(request.auth_plugin_data, expected_data.as_slice());
}

#[test]
fn decodes_auth_more_data() {
    let data = decode_auth_more_data(&[0x01, 0x03]).unwrap();
    assert_eq!(data.data, [0x03]);

    let data = decode_auth_more_data(&[0x01, 0x04]).unwrap();
    assert_eq!(data.data, [0x04]);

    assert!(decode_auth_more_data(&[0x00, 0x03]).is_err());
}

#[test]
fn decodes_local_infile_request() {
    let request = decode_local_infile_request(b"\xfb/tmp/data.txt").unwrap();
    assert_eq!(request.filename, b"/tmp/data.txt");
    assert!(decode_local_infile_request(b"no-header").is_err());
}

#[test]
fn decodes_prepare_ok() {
    let mut payload = vec![0x00];
    payload.extend_from_slice(&9u32.to_le_bytes());
    payload.extend_from_slice(&2u16.to_le_bytes()); // columns
    payload.extend_from_slice(&1u16.to_le_bytes()); // parameters
    payload.push(0); // reserved
    payload.extend_from_slice(&3u16.to_le_bytes()); // warnings

    let ok = decode_prepare_ok(&payload).unwrap();
    assert_eq!(ok.statement_id, 9);
    assert_eq!(ok.column_count, 2);
    assert_eq!(ok.parameter_count, 1);
    assert_eq!(ok.warning_count, 3);
    assert!(decode_prepare_ok(&payload[..payload.len() - 1]).is_err());
}

#[test]
fn decodes_result_set_column_count() {
    assert_eq!(decode_column_count(&[1]).unwrap(), 1);
    assert_eq!(decode_column_count(&[0xFC, 0x2C, 0x01]).unwrap(), 300);

    assert!(decode_column_count(&[0]).is_err());
    assert!(decode_column_count(&[0xFF]).is_err());
    assert!(decode_column_count(&[1, 0]).is_err());
}

#[test]
fn decodes_column_definition_and_flags() {
    let flags = column_flags::UNSIGNED | column_flags::BINARY;
    let payload = column_definition_payload("id", ColumnType::Long.to_wire(), flags, 0x0C, [0, 0]);

    let column = ColumnDefinition::parse(&payload).unwrap();
    assert_eq!(column.catalog, "def");
    assert_eq!(column.schema, "app");
    assert_eq!(column.table, "users");
    assert_eq!(column.org_table, "users");
    assert_eq!(column.name, "id");
    assert_eq!(column.org_name, "id");
    assert_eq!(column.character_set, 33);
    assert_eq!(column.column_length, 11);
    assert_eq!(column.column_type, ColumnType::Long);
    assert_eq!(column.flags, flags);
    assert_eq!(column.decimals, 0);
    assert!(column.is_unsigned());
    assert!(column.is_binary());
}

#[test]
fn column_definition_preserves_unknown_type_codes() {
    let payload = column_definition_payload("v", 0x42, 0, 0x0C, [0, 0]);
    let column = ColumnDefinition::parse(&payload).unwrap();
    assert_eq!(column.column_type, ColumnType::Other(0x42));
}

#[test]
fn column_definition_rejects_invalid_markers_filler_and_trailing_bytes() {
    let bad_marker = column_definition_payload("id", 3, 0, 0x0B, [0, 0]);
    assert!(ColumnDefinition::parse(&bad_marker).is_err());

    let bad_filler = column_definition_payload("id", 3, 0, 0x0C, [1, 0]);
    assert!(ColumnDefinition::parse(&bad_filler).is_err());

    let mut trailing = column_definition_payload("id", 3, 0, 0x0C, [0, 0]);
    trailing.push(0);
    assert!(ColumnDefinition::parse(&trailing).is_err());

    let valid = column_definition_payload("id", 3, 0, 0x0C, [0, 0]);
    assert!(ColumnDefinition::parse(&valid[..valid.len() - 1]).is_err());
}
