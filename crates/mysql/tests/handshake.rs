//! Handshake decoding and `HandshakeResponse41` encoding tests.

mod support;

use ring_orm_mysql::Error;
use ring_orm_mysql::proto::*;
use support::{handshake_payload, packet, push_lenenc_int};

fn typical_part2() -> &'static [u8] {
    b"abcdefghijkl\0"
}

#[test]
fn decodes_handshake_with_caching_sha2_plugin() {
    let capabilities = capability::PROTOCOL_41
        | capability::SECURE_CONNECTION
        | capability::PLUGIN_AUTH
        | capability::TRANSACTIONS
        | capability::DEPRECATE_EOF;
    let payload = handshake_payload(
        capabilities,
        Some("caching_sha2_password"),
        21,
        typical_part2(),
    );

    let handshake = HandshakeV10::parse(&payload).unwrap();
    assert_eq!(handshake.protocol_version, 10);
    assert_eq!(handshake.server_version, "8.0.36");
    assert_eq!(handshake.connection_id, 42);
    assert_eq!(handshake.auth_plugin_data_part_1, b"12345678");
    assert_eq!(handshake.capabilities, capabilities);
    assert_eq!(handshake.character_set, 45);
    assert_eq!(handshake.status_flags, 0x0002);
    assert_eq!(handshake.auth_plugin_data_len, 21);
    assert_eq!(handshake.auth_plugin_data_part_2, typical_part2());
    assert_eq!(handshake.auth_plugin_name, "caching_sha2_password");
    assert!(handshake.supports(capability::PROTOCOL_41));
    assert!(handshake.supports(capability::DEPRECATE_EOF));
    assert!(!handshake.supports(capability::COMPRESS));
}

#[test]
fn decodes_handshake_without_plugin_auth() {
    let capabilities = capability::PROTOCOL_41 | capability::SECURE_CONNECTION;
    let payload = handshake_payload(capabilities, None, 0, &[0u8; 13]);

    let handshake = HandshakeV10::parse(&payload).unwrap();
    assert_eq!(handshake.auth_plugin_data_part_2, [0u8; 13].as_slice());
    assert!(handshake.auth_plugin_name.is_empty());
    assert!(!handshake.supports(capability::PLUGIN_AUTH));
}

#[test]
fn decodes_handshake_without_secure_connection() {
    let capabilities = capability::PROTOCOL_41;
    let payload = handshake_payload(capabilities, None, 0, &[]);

    let handshake = HandshakeV10::parse(&payload).unwrap();
    assert!(handshake.auth_plugin_data_part_2.is_empty());
    assert!(handshake.auth_plugin_name.is_empty());
    assert_eq!(handshake.auth_plugin_data_len, 0);
}

#[test]
fn rejects_unsupported_protocol_version() {
    let mut payload = handshake_payload(
        capability::PROTOCOL_41 | capability::SECURE_CONNECTION,
        None,
        21,
        typical_part2(),
    );
    payload[0] = 9;

    let error = HandshakeV10::parse(&payload).unwrap_err();
    assert!(
        matches!(error, Error::Protocol(ref message) if message.contains("protocol version")),
        "unexpected error: {error}"
    );
}

#[test]
fn rejects_truncated_and_trailing_handshake_bytes() {
    let payload = handshake_payload(
        capability::PROTOCOL_41 | capability::SECURE_CONNECTION | capability::PLUGIN_AUTH,
        Some("mysql_native_password"),
        21,
        typical_part2(),
    );

    assert!(HandshakeV10::parse(&payload[..payload.len() - 1]).is_err());

    let mut extended = payload;
    extended.push(0);
    assert!(HandshakeV10::parse(&extended).is_err());
}

#[test]
fn rejects_non_utf8_server_version() {
    let payload = [10, 0xFF, 0];
    assert!(HandshakeV10::parse(&payload).is_err());
}

#[test]
fn encodes_handshake_response_with_secure_auth() {
    let capabilities = capability::PROTOCOL_41
        | capability::SECURE_CONNECTION
        | capability::PLUGIN_AUTH
        | capability::CONNECT_WITH_DB
        | capability::TRANSACTIONS;
    let response = HandshakeResponse {
        capabilities,
        max_packet_size: 0x0100_0000,
        character_set: 45,
        user: "app",
        auth_response: b"token",
        database: Some("app"),
        auth_plugin_name: Some("mysql_native_password"),
    };

    let mut out = Vec::new();
    encode_handshake_response(&mut out, 1, &response).unwrap();

    let mut payload = Vec::new();
    payload.extend_from_slice(&capabilities.to_le_bytes());
    payload.extend_from_slice(&0x0100_0000u32.to_le_bytes());
    payload.push(45);
    payload.extend_from_slice(&[0; 23]);
    payload.extend_from_slice(b"app\0");
    payload.push(5);
    payload.extend_from_slice(b"token");
    payload.extend_from_slice(b"app\0");
    payload.extend_from_slice(b"mysql_native_password\0");

    assert_eq!(out, packet(1, &payload));
}

#[test]
fn encodes_handshake_response_with_length_encoded_auth() {
    let capabilities = capability::PROTOCOL_41
        | capability::SECURE_CONNECTION
        | capability::PLUGIN_AUTH
        | capability::PLUGIN_AUTH_LENENC_CLIENT_DATA;
    let auth_response = vec![0xABu8; 300];
    let response = HandshakeResponse {
        capabilities,
        max_packet_size: 16_777_215,
        character_set: 45,
        user: "u",
        auth_response: &auth_response,
        database: None,
        auth_plugin_name: Some("caching_sha2_password"),
    };

    let mut out = Vec::new();
    encode_handshake_response(&mut out, 0, &response).unwrap();

    let mut payload = Vec::new();
    payload.extend_from_slice(&capabilities.to_le_bytes());
    payload.extend_from_slice(&16_777_215u32.to_le_bytes());
    payload.push(45);
    payload.extend_from_slice(&[0; 23]);
    payload.extend_from_slice(b"u\0");
    push_lenenc_int(&mut payload, 300);
    payload.extend_from_slice(&auth_response);
    payload.extend_from_slice(b"caching_sha2_password\0");

    assert_eq!(out, packet(0, &payload));
}

#[test]
fn encodes_handshake_response_with_nul_terminated_auth() {
    let capabilities = capability::PROTOCOL_41;
    let response = HandshakeResponse {
        capabilities,
        max_packet_size: 0,
        character_set: 45,
        user: "u",
        auth_response: b"token",
        database: None,
        auth_plugin_name: None,
    };

    let mut out = Vec::new();
    encode_handshake_response(&mut out, 1, &response).unwrap();

    let mut payload = Vec::new();
    payload.extend_from_slice(&capabilities.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.push(45);
    payload.extend_from_slice(&[0; 23]);
    payload.extend_from_slice(b"u\0");
    payload.extend_from_slice(b"token\0");

    assert_eq!(out, packet(1, &payload));
}

#[test]
fn encodes_ssl_request() {
    let capabilities = capability::SSL | capability::PROTOCOL_41;
    let mut out = Vec::new();
    encode_ssl_request(&mut out, 1, capabilities, 0x00FF_FFFF, 45).unwrap();

    let mut payload = Vec::new();
    payload.extend_from_slice(&capabilities.to_le_bytes());
    payload.extend_from_slice(&0x00FF_FFFFu32.to_le_bytes());
    payload.push(45);
    payload.extend_from_slice(&[0; 23]);
    assert_eq!(payload.len(), 32);
    assert_eq!(out, packet(1, &payload));

    let mut out = vec![0xAA];
    assert!(encode_ssl_request(&mut out, 1, capability::PROTOCOL_41, 0, 45).is_err());
    assert_eq!(out, vec![0xAA]);
}

#[test]
fn handshake_response_rejects_missing_protocol_41() {
    let response = HandshakeResponse {
        capabilities: capability::SECURE_CONNECTION,
        max_packet_size: 0,
        character_set: 45,
        user: "u",
        auth_response: b"x",
        database: None,
        auth_plugin_name: None,
    };
    let mut out = vec![0xAA];
    assert!(encode_handshake_response(&mut out, 0, &response).is_err());
    assert_eq!(out, vec![0xAA]);
}

#[test]
fn handshake_response_rejects_unsupported_capabilities() {
    for unsupported in [
        capability::COMPRESS,
        capability::CONNECT_ATTRS,
        capability::SESSION_TRACK,
        capability::QUERY_ATTRIBUTES,
    ] {
        let response = HandshakeResponse {
            capabilities: capability::PROTOCOL_41 | unsupported,
            max_packet_size: 0,
            character_set: 45,
            user: "u",
            auth_response: b"x",
            database: None,
            auth_plugin_name: None,
        };
        let mut out = vec![0xAA];
        assert!(
            encode_handshake_response(&mut out, 0, &response).is_err(),
            "capability {unsupported:#x} was accepted"
        );
        assert_eq!(out, vec![0xAA]);
    }
}

#[test]
fn handshake_response_validates_optional_field_pairing() {
    let cases = [
        HandshakeResponse {
            capabilities: capability::PROTOCOL_41 | capability::CONNECT_WITH_DB,
            max_packet_size: 0,
            character_set: 45,
            user: "u",
            auth_response: b"x",
            database: None,
            auth_plugin_name: None,
        },
        HandshakeResponse {
            capabilities: capability::PROTOCOL_41,
            max_packet_size: 0,
            character_set: 45,
            user: "u",
            auth_response: b"x",
            database: Some("app"),
            auth_plugin_name: None,
        },
        HandshakeResponse {
            capabilities: capability::PROTOCOL_41 | capability::PLUGIN_AUTH,
            max_packet_size: 0,
            character_set: 45,
            user: "u",
            auth_response: b"x",
            database: None,
            auth_plugin_name: None,
        },
        HandshakeResponse {
            capabilities: capability::PROTOCOL_41,
            max_packet_size: 0,
            character_set: 45,
            user: "u",
            auth_response: b"x",
            database: None,
            auth_plugin_name: Some("mysql_native_password"),
        },
    ];

    for response in cases {
        let mut out = Vec::new();
        assert!(
            encode_handshake_response(&mut out, 0, &response).is_err(),
            "inconsistent optional fields were accepted"
        );
        assert!(out.is_empty());
    }
}

#[test]
fn handshake_response_rejects_nul_bytes_in_strings() {
    let response = HandshakeResponse {
        capabilities: capability::PROTOCOL_41 | capability::SECURE_CONNECTION,
        max_packet_size: 0,
        character_set: 45,
        user: "a\0b",
        auth_response: b"x",
        database: None,
        auth_plugin_name: None,
    };
    let mut out = vec![0xAA];
    assert!(encode_handshake_response(&mut out, 0, &response).is_err());
    assert_eq!(out, vec![0xAA]);

    let response = HandshakeResponse {
        capabilities: capability::PROTOCOL_41,
        max_packet_size: 0,
        character_set: 45,
        user: "u",
        auth_response: b"a\0b",
        database: None,
        auth_plugin_name: None,
    };
    let mut out = vec![0xAA];
    assert!(encode_handshake_response(&mut out, 0, &response).is_err());
    assert_eq!(out, vec![0xAA]);
}

#[test]
fn handshake_response_rejects_long_secure_auth_response() {
    let auth_response = vec![0u8; 256];
    let response = HandshakeResponse {
        capabilities: capability::PROTOCOL_41 | capability::SECURE_CONNECTION,
        max_packet_size: 0,
        character_set: 45,
        user: "u",
        auth_response: &auth_response,
        database: None,
        auth_plugin_name: None,
    };
    let mut out = vec![0xAA];
    assert!(encode_handshake_response(&mut out, 0, &response).is_err());
    assert_eq!(out, vec![0xAA]);
}
