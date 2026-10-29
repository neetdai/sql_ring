//! A scripted PostgreSQL server used by the protocol tests.
//!
//! It speaks just enough of protocol v3 to drive the client: startup, the three
//! authentication flows (trust, MD5, SCRAM-SHA-256), extended queries and
//! simple queries. Running the real byte sequences - instead of mocking the
//! driver - is what makes these tests meaningful.

#![allow(dead_code)]

use bytes::{Buf, BufMut, BytesMut};
use postgres_protocol::authentication::md5_hash;
use sql_ring_core::{Buffered, Io};

fn be_i16(bytes: &[u8]) -> i16 {
    i16::from_be_bytes([bytes[0], bytes[1]])
}

fn be_i32(bytes: &[u8]) -> i32 {
    i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Build a backend frame (tag + length + body).
pub(crate) fn frame(tag: u8, body: &[u8]) -> BytesMut {
    let mut buffer = BytesMut::with_capacity(body.len() + 5);
    buffer.put_u8(tag);
    buffer.put_i32(i32::try_from(body.len() + 4).expect("frame fits in i32"));
    buffer.extend_from_slice(body);
    buffer
}

fn concat(parts: &[&[u8]]) -> BytesMut {
    let mut body = BytesMut::new();
    for part in parts {
        body.extend_from_slice(part);
    }
    body
}

fn cstr(value: &str) -> Vec<u8> {
    let mut bytes = value.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

pub(crate) fn auth_ok() -> BytesMut {
    frame(b'R', &0i32.to_be_bytes())
}

pub(crate) fn auth_cleartext() -> BytesMut {
    frame(b'R', &3i32.to_be_bytes())
}

pub(crate) fn auth_md5(salt: [u8; 4]) -> BytesMut {
    frame(b'R', &concat(&[&5i32.to_be_bytes(), &salt]))
}

pub(crate) fn auth_sasl() -> BytesMut {
    // AuthenticationSASL: 10, then a list of mechanisms terminated by an empty
    // string.
    frame(
        b'R',
        &concat(&[&10i32.to_be_bytes(), &cstr("SCRAM-SHA-256"), &[0]]),
    )
}

pub(crate) fn auth_sasl_continue(data: &[u8]) -> BytesMut {
    frame(b'R', &concat(&[&11i32.to_be_bytes(), data]))
}

pub(crate) fn auth_sasl_final(data: &[u8]) -> BytesMut {
    frame(b'R', &concat(&[&12i32.to_be_bytes(), data]))
}

pub(crate) fn parameter_status(name: &str, value: &str) -> BytesMut {
    frame(b'S', &concat(&[&cstr(name), &cstr(value)]))
}

pub(crate) fn backend_key(process_id: i32, secret_key: i32) -> BytesMut {
    frame(
        b'K',
        &concat(&[&process_id.to_be_bytes(), &secret_key.to_be_bytes()]),
    )
}

pub(crate) fn ready(status: u8) -> BytesMut {
    frame(b'Z', &[status])
}

pub(crate) fn parse_complete() -> BytesMut {
    frame(b'1', &[])
}

pub(crate) fn bind_complete() -> BytesMut {
    frame(b'2', &[])
}

pub(crate) fn no_data() -> BytesMut {
    frame(b'n', &[])
}

pub(crate) fn command_complete(tag: &str) -> BytesMut {
    frame(b'C', &cstr(tag))
}

pub(crate) fn parameter_description(oids: &[i32]) -> BytesMut {
    let mut body = BytesMut::new();
    body.put_i16(i16::try_from(oids.len()).expect("few parameters"));
    for oid in oids {
        body.put_i32(*oid);
    }
    frame(b't', &body)
}

/// One column of a `RowDescription`: name, type OID and type size.
pub(crate) struct FakeColumn<'a> {
    pub name: &'a str,
    pub type_oid: i32,
    pub type_size: i16,
}

pub(crate) fn row_description(columns: &[FakeColumn<'_>]) -> BytesMut {
    let mut body = BytesMut::new();
    body.put_i16(i16::try_from(columns.len()).expect("few columns"));
    for column in columns {
        body.extend_from_slice(&cstr(column.name));
        body.put_i32(0); // table OID
        body.put_i16(0); // column attribute number
        body.put_i32(column.type_oid);
        body.put_i16(column.type_size);
        body.put_i32(-1); // type modifier
        body.put_i16(1); // binary format
    }
    frame(b'T', &body)
}

pub(crate) fn data_row(values: &[Option<&[u8]>]) -> BytesMut {
    let mut body = BytesMut::new();
    body.put_i16(i16::try_from(values.len()).expect("few values"));
    for value in values {
        match value {
            Some(bytes) => {
                body.put_i32(i32::try_from(bytes.len()).expect("value fits"));
                body.extend_from_slice(bytes);
            }
            None => body.put_i32(-1),
        }
    }
    frame(b'D', &body)
}

pub(crate) fn error_response(fields: &[(u8, &str)]) -> BytesMut {
    let mut body = BytesMut::new();
    for (tag, value) in fields {
        body.put_u8(*tag);
        body.extend_from_slice(&cstr(value));
    }
    body.put_u8(0);
    frame(b'E', &body)
}

/// The parts of a `Bind` message the tests care about.
pub(crate) struct BindInfo {
    pub formats: Vec<i16>,
    pub values: Vec<Option<Vec<u8>>>,
    pub result_formats: Vec<i16>,
}

/// The parts of a `Parse` message the tests care about.
pub(crate) struct ParseInfo {
    pub query: String,
    pub param_oids: Vec<i32>,
}

fn take_cstr(payload: &[u8], cursor: &mut usize) -> String {
    let start = *cursor;
    while payload.get(*cursor).copied().unwrap_or(0) != 0 {
        *cursor += 1;
    }
    let value = String::from_utf8_lossy(&payload[start..*cursor]).into_owned();
    *cursor += 1;
    value
}

pub(crate) fn parse_parse(payload: &[u8]) -> ParseInfo {
    let mut cursor = 0;
    let _name = take_cstr(payload, &mut cursor);
    let query = take_cstr(payload, &mut cursor);
    let count = be_i16(&payload[cursor..]);
    cursor += 2;
    let mut param_oids = Vec::new();
    for _ in 0..count {
        param_oids.push(be_i32(&payload[cursor..]));
        cursor += 4;
    }
    ParseInfo { query, param_oids }
}

pub(crate) fn parse_bind(payload: &[u8]) -> BindInfo {
    let mut cursor = 0;
    let _portal = take_cstr(payload, &mut cursor);
    let _statement = take_cstr(payload, &mut cursor);
    let format_count = be_i16(&payload[cursor..]);
    cursor += 2;
    let mut formats = Vec::new();
    for _ in 0..format_count {
        formats.push(be_i16(&payload[cursor..]));
        cursor += 2;
    }
    let value_count = be_i16(&payload[cursor..]);
    cursor += 2;
    let mut values = Vec::new();
    for _ in 0..value_count {
        let len = be_i32(&payload[cursor..]);
        cursor += 4;
        if len < 0 {
            values.push(None);
        } else {
            let len = usize::try_from(len).expect("non-negative length");
            values.push(Some(payload[cursor..cursor + len].to_vec()));
            cursor += len;
        }
    }
    let result_format_count = be_i16(&payload[cursor..]);
    cursor += 2;
    let mut result_formats = Vec::new();
    for _ in 0..result_format_count {
        result_formats.push(be_i16(&payload[cursor..]));
        cursor += 2;
    }
    BindInfo {
        formats,
        values,
        result_formats,
    }
}

/// A scripted server over any transport: an in-memory pipe in the protocol
/// tests, a real TCP stream in the end-to-end test.
pub(crate) struct FakeServer<I: Io> {
    stream: Buffered<I>,
}

impl<I: Io> FakeServer<I> {
    pub(crate) fn new(io: I) -> Self {
        Self {
            stream: Buffered::new(io),
        }
    }

    async fn ensure(&mut self, needed: usize) {
        while self.stream.buffered() < needed {
            let read = self.stream.fill().await.expect("server read");
            assert!(read > 0, "client closed the connection unexpectedly");
        }
    }

    /// Read the startup message, returning `(key, value)` pairs in order.
    pub(crate) async fn read_startup(&mut self) -> Vec<(String, String)> {
        self.ensure(4).await;
        let length = usize::try_from(be_i32(self.stream.buffer())).expect("positive length");
        self.ensure(length).await;
        let mut message = self.stream.buffer_mut().split_to(length);
        message.advance(4); // length
        message.advance(4); // protocol version
        let mut parameters = Vec::new();
        loop {
            let mut cursor = 0;
            let key = take_cstr(&message, &mut cursor);
            if key.is_empty() {
                break;
            }
            message.advance(cursor);
            let mut cursor = 0;
            let value = take_cstr(&message, &mut cursor);
            message.advance(cursor);
            parameters.push((key, value));
        }
        parameters
    }

    /// Read one frontend frame, returning its tag and payload.
    pub(crate) async fn read_frontend(&mut self) -> (u8, BytesMut) {
        self.ensure(5).await;
        let length =
            usize::try_from(be_i32(&self.stream.buffer()[1..5])).expect("positive frame length");
        let total = length + 1;
        self.ensure(total).await;
        let mut frame = self.stream.buffer_mut().split_to(total);
        let tag = frame[0];
        frame.advance(5);
        (tag, frame)
    }

    pub(crate) async fn send(&mut self, frame: BytesMut) {
        self.stream
            .write_all(frame)
            .await
            .expect("server write succeeds");
    }

    pub(crate) async fn send_all(&mut self, frames: Vec<BytesMut>) {
        let mut combined = BytesMut::new();
        for frame in frames {
            combined.extend_from_slice(&frame);
        }
        self.send(combined).await;
    }

    /// Handle one extended-protocol round trip.
    ///
    /// Returns the `Parse` and `Bind` payloads so a test can assert on the
    /// bytes the client produced.
    pub(crate) async fn read_extended(&mut self) -> (ParseInfo, BindInfo) {
        let (tag, parse_payload) = self.read_frontend().await;
        assert_eq!(tag, b'P', "expected Parse");
        let (tag, bind_payload) = self.read_frontend().await;
        assert_eq!(tag, b'B', "expected Bind");
        let (tag, _) = self.read_frontend().await;
        assert_eq!(tag, b'D', "expected Describe");
        let (tag, _) = self.read_frontend().await;
        assert_eq!(tag, b'E', "expected Execute");
        let (tag, _) = self.read_frontend().await;
        assert_eq!(tag, b'S', "expected Sync");
        (parse_parse(&parse_payload), parse_bind(&bind_payload))
    }

    /// Handle one simple query round trip, returning the SQL text.
    pub(crate) async fn read_simple(&mut self) -> String {
        let (tag, payload) = self.read_frontend().await;
        assert_eq!(tag, b'Q', "expected Query");
        let mut cursor = 0;
        take_cstr(&payload, &mut cursor)
    }

    /// Finish a handshake that needs no authentication.
    pub(crate) async fn finish_trusted_startup(&mut self) {
        self.send_all(vec![
            auth_ok(),
            parameter_status("server_version", "16.0"),
            parameter_status("client_encoding", "UTF8"),
            backend_key(4242, 99),
            ready(b'I'),
        ])
        .await;
    }

    /// Read a password response, returning its payload as text.
    pub(crate) async fn read_password(&mut self) -> String {
        let (tag, payload) = self.read_frontend().await;
        assert_eq!(tag, b'p', "expected a password response");
        let mut cursor = 0;
        take_cstr(&payload, &mut cursor)
    }

    /// Read a SASL initial response, returning `(mechanism, data)`.
    pub(crate) async fn read_sasl_initial(&mut self) -> (String, Vec<u8>) {
        let (tag, payload) = self.read_frontend().await;
        assert_eq!(tag, b'p', "expected SASLInitialResponse");
        let mut cursor = 0;
        let mechanism = take_cstr(&payload, &mut cursor);
        let length = usize::try_from(be_i32(&payload[cursor..])).expect("positive length");
        cursor += 4;
        (mechanism, payload[cursor..cursor + length].to_vec())
    }

    /// Read a bare SASL response payload.
    pub(crate) async fn read_sasl_response(&mut self) -> Vec<u8> {
        let (tag, payload) = self.read_frontend().await;
        assert_eq!(tag, b'p', "expected SASLResponse");
        payload.to_vec()
    }

    /// Expect `Terminate`.
    pub(crate) async fn expect_terminate(&mut self) {
        let (tag, _) = self.read_frontend().await;
        assert_eq!(tag, b'X', "expected Terminate");
    }
}

/// The expected password hash for an MD5 challenge, computed independently.
pub(crate) fn expected_md5(user: &str, password: &str, salt: [u8; 4]) -> String {
    md5_hash(user.as_bytes(), password.as_bytes(), salt)
}

// ----- SCRAM-SHA-256, server side (test only) -----------------------------
//
// The client verifies the server signature, so a fake server has to compute a
// correct SCRAM exchange. This mirrors the algorithm in RFC 5802 and is the
// independent implementation the client is checked against.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

const SERVER_NONCE: &str = "sqlRingServerNonce";
const SCRAM_ITERATIONS: u32 = 4096;

pub(crate) struct ScramServer {
    password: String,
    salt: Vec<u8>,
    bare_client_first: String,
    server_first: String,
}

impl ScramServer {
    pub(crate) fn new(password: &str) -> Self {
        Self {
            password: password.to_owned(),
            salt: b"0123456789abcdef".to_vec(),
            bare_client_first: String::new(),
            server_first: String::new(),
        }
    }

    /// Consume the client-first message, return the server-first message.
    pub(crate) fn first(&mut self, client_first: &[u8]) -> String {
        let text = String::from_utf8(client_first.to_vec()).expect("client first is UTF-8");
        let bare = text
            .strip_prefix("n,,")
            .expect("client sends the SCRAM gs2 header")
            .to_owned();
        let nonce = bare.strip_prefix("n=,r=").expect("client nonce").to_owned();
        self.bare_client_first = bare;
        self.server_first = format!(
            "r={nonce}{SERVER_NONCE},s={},i={SCRAM_ITERATIONS}",
            STANDARD.encode(&self.salt)
        );
        self.server_first.clone()
    }

    /// Verify the client proof and return the server-final message.
    pub(crate) fn finish(&self, client_final: &[u8]) -> String {
        let text = String::from_utf8(client_final.to_vec()).expect("client final is UTF-8");
        let proof_start = text.rfind(",p=").expect("client proof") + 3;
        let without_proof = &text[..proof_start - 3];
        let auth_message = format!(
            "{},{},{}",
            self.bare_client_first, self.server_first, without_proof
        );

        let salted = hi(self.password.as_bytes(), &self.salt, SCRAM_ITERATIONS);
        let client_key = hmac_sha256(&salted, b"Client Key");
        let stored_key = Sha256::digest(&client_key);
        let client_signature = hmac_sha256(&stored_key, auth_message.as_bytes());
        let expected_proof: Vec<u8> = client_key
            .iter()
            .zip(client_signature.iter())
            .map(|(key, signature)| key ^ signature)
            .collect();
        assert_eq!(
            STANDARD.encode(&expected_proof),
            &text[proof_start..],
            "the client proof does not match the password"
        );

        let server_key = hmac_sha256(&salted, b"Server Key");
        let server_signature = hmac_sha256(&server_key, auth_message.as_bytes());
        format!("v={}", STANDARD.encode(server_signature))
    }
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn hi(password: &[u8], salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(password).expect("HMAC accepts any key length");
    mac.update(salt);
    mac.update(&[0, 0, 0, 1]);
    let mut previous = mac.finalize().into_bytes();
    let mut result = previous;
    for _ in 1..iterations {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(password).expect("HMAC accepts any key length");
        mac.update(&previous);
        previous = mac.finalize().into_bytes();
        for (output, byte) in result.iter_mut().zip(previous.iter()) {
            *output ^= byte;
        }
    }
    result.into()
}

/// Answer `SELECT 1` on an already authenticated connection.
///
/// Covers both round trips: the `Describe` that teaches the client the (empty)
/// parameter list, and the extended query that returns one `int4` row.
pub(crate) async fn serve_select_one<I: Io>(server: &mut FakeServer<I>) {
    let (tag, parse_payload) = server.read_frontend().await;
    assert_eq!(tag, b'P', "expected Parse");
    assert_eq!(parse_parse(&parse_payload).query, "SELECT 1");
    let (tag, describe_payload) = server.read_frontend().await;
    assert_eq!(tag, b'D', "expected Describe");
    assert_eq!(describe_payload[0], b'S');
    let (tag, _) = server.read_frontend().await;
    assert_eq!(tag, b'S', "expected Sync");
    server
        .send_all(vec![
            parse_complete(),
            parameter_description(&[]),
            no_data(),
            ready(b'I'),
        ])
        .await;

    let (_parse, _bind) = server.read_extended().await;
    server
        .send_all(vec![
            parse_complete(),
            bind_complete(),
            row_description(&[FakeColumn {
                name: "?column?",
                type_oid: 23, // int4
                type_size: 4,
            }]),
            data_row(&[Some(&1i32.to_be_bytes()[..])]),
            command_complete("SELECT 1"),
            ready(b'I'),
        ])
        .await;
}
