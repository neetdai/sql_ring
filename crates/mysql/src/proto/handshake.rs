//! Handshake exchange: `HandshakeV10` decoding and `HandshakeResponse41`
//! encoding.
//!
//! Authentication algorithms themselves (for example computing the
//! `mysql_native_password` or `caching_sha2_password` response) belong to the
//! connection/authentication layer. This module only describes the bytes on
//! the wire: the server's challenge is decoded into borrowed fields, and the
//! client's response is encoded from caller-supplied auth-response bytes.
//!
//! # Incremental / sans-io
//!
//! [`HandshakeV10::parse`] takes a complete packet payload; the caller obtains
//! it from [`decode_packet`](super::decode_packet). The encoder functions append
//! complete packets to the caller's buffer and never touch a socket.

use ring_orm_db::{Error, Result};

use super::frame::packet;
use super::wire::{Cursor, capability, write_lenenc_int};

/// A parsed server `HandshakeV10` packet.
///
/// The authentication data is split across two wire fields; both parts borrow
/// from the packet payload. Some servers include a trailing NUL terminator in
/// the second part, so authentication code should strip it when the selected
/// plugin expects a 20-byte nonce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandshakeV10<'a> {
    /// Protocol version; must be `10` for this decoder.
    pub protocol_version: u8,
    /// Server version string, for example `"8.0.36"`.
    pub server_version: &'a str,
    /// Connection id assigned by the server.
    pub connection_id: u32,
    /// The first eight bytes of the authentication plugin data.
    pub auth_plugin_data_part_1: &'a [u8],
    /// Capability flags advertised by the server.
    pub capabilities: u32,
    /// Server's default character set/collation id.
    pub character_set: u8,
    /// Server status flags.
    pub status_flags: u16,
    /// Declared length of the authentication plugin data.
    pub auth_plugin_data_len: u8,
    /// The second part of the authentication plugin data.
    pub auth_plugin_data_part_2: &'a [u8],
    /// Authentication plugin name, or an empty string when the server does not
    /// advertise `CLIENT_PLUGIN_AUTH`.
    pub auth_plugin_name: &'a str,
}

impl<'a> HandshakeV10<'a> {
    /// Parses a server handshake packet payload (without the four-byte packet
    /// header).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when the protocol version is not `10`, a
    /// field is truncated, a protocol string is not UTF-8, or trailing bytes
    /// remain.
    ///
    /// # Examples
    ///
    /// ```
    /// use ring_orm_mysql::proto::HandshakeV10;
    ///
    /// let mut payload = vec![10];
    /// payload.extend_from_slice(b"8.0.36\0");
    /// payload.extend_from_slice(&7u32.to_le_bytes()); // connection id
    /// payload.extend_from_slice(&[1; 8]); // auth-plugin-data part 1
    /// payload.push(0); // filler
    /// payload.extend_from_slice(&0x8200u16.to_le_bytes()); // capabilities (lower)
    /// payload.push(45); // character set: utf8mb4_general_ci
    /// payload.extend_from_slice(&2u16.to_le_bytes()); // status: autocommit
    /// payload.extend_from_slice(&0x0008u16.to_le_bytes()); // capabilities (upper)
    /// payload.push(21); // auth plugin data length
    /// payload.extend_from_slice(&[0; 10]); // reserved
    /// payload.extend_from_slice(&[2; 13]); // auth-plugin-data part 2
    /// payload.extend_from_slice(b"caching_sha2_password\0");
    ///
    /// let handshake = HandshakeV10::parse(&payload)?;
    /// assert_eq!(handshake.protocol_version, 10);
    /// assert_eq!(handshake.server_version, "8.0.36");
    /// assert_eq!(handshake.auth_plugin_name, "caching_sha2_password");
    /// # Ok::<(), ring_orm_mysql::Error>(())
    /// ```
    pub fn parse(payload: &'a [u8]) -> Result<Self> {
        let mut cursor = Cursor::new(payload);
        let protocol_version = cursor.take_u8("HandshakeV10 protocol version")?;
        if protocol_version != 10 {
            return Err(Error::Protocol(format!(
                "unsupported MySQL protocol version {protocol_version}; expected 10"
            )));
        }
        let server_version = cursor.take_cstr("HandshakeV10 server version")?;
        let connection_id = cursor.take_u32_le("HandshakeV10 connection id")?;
        let auth_plugin_data_part_1 = cursor.take(8, "HandshakeV10 auth plugin data part 1")?;
        let _filler = cursor.take_u8("HandshakeV10 filler")?;
        let capability_flags_lower = cursor.take_u16_le("HandshakeV10 capability flags (lower)")?;
        let character_set = cursor.take_u8("HandshakeV10 character set")?;
        let status_flags = cursor.take_u16_le("HandshakeV10 status flags")?;
        let capability_flags_upper = cursor.take_u16_le("HandshakeV10 capability flags (upper)")?;
        let capabilities =
            u32::from(capability_flags_lower) | (u32::from(capability_flags_upper) << 16);
        let auth_plugin_data_len = cursor.take_u8("HandshakeV10 auth plugin data length")?;
        let _reserved = cursor.take(10, "HandshakeV10 reserved bytes")?;

        let auth_plugin_data_part_2 = if capabilities & capability::SECURE_CONNECTION != 0 {
            let len = usize::from(auth_plugin_data_len).saturating_sub(8).max(13);
            cursor.take(len, "HandshakeV10 auth plugin data part 2")?
        } else {
            &[]
        };
        let auth_plugin_name = if capabilities & capability::PLUGIN_AUTH != 0 {
            cursor.take_cstr("HandshakeV10 auth plugin name")?
        } else {
            ""
        };
        cursor.finish("HandshakeV10")?;

        Ok(Self {
            protocol_version,
            server_version,
            connection_id,
            auth_plugin_data_part_1,
            capabilities,
            character_set,
            status_flags,
            auth_plugin_data_len,
            auth_plugin_data_part_2,
            auth_plugin_name,
        })
    }

    /// Returns `true` when the server advertised the given capability flag.
    pub fn supports(&self, flag: u32) -> bool {
        self.capabilities & flag != 0
    }
}

/// The fields of a `HandshakeResponse41` packet.
///
/// `capabilities` selects the auth-response encoding and determines which
/// optional fields are present:
///
/// - `CONNECT_WITH_DB` requires `database`;
/// - `PLUGIN_AUTH` requires `auth_plugin_name`;
/// - `CONNECT_ATTRS` is not supported by this encoder.
///
/// `capabilities` must include [`capability::PROTOCOL_41`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandshakeResponse<'a> {
    /// Client capability flags.
    pub capabilities: u32,
    /// Maximum packet size the client accepts.
    pub max_packet_size: u32,
    /// Client character set/collation id.
    pub character_set: u8,
    /// User name.
    pub user: &'a str,
    /// Authentication response bytes for the selected plugin.
    pub auth_response: &'a [u8],
    /// Default database, required when `CONNECT_WITH_DB` is set.
    pub database: Option<&'a str>,
    /// Authentication plugin name, required when `PLUGIN_AUTH` is set.
    pub auth_plugin_name: Option<&'a str>,
}

/// Capability flags whose wire formats this protocol layer does not implement.
///
/// Setting one of these in [`HandshakeResponse::capabilities`] would negotiate
/// a format the decoders/encoders cannot read or write, so the encoder rejects
/// it instead of producing a connection that will desynchronise later.
const UNSUPPORTED_CAPABILITIES: u32 = capability::COMPRESS
    | capability::CONNECT_ATTRS
    | capability::SESSION_TRACK
    | capability::OPTIONAL_RESULTSET_METADATA
    | capability::ZSTD_COMPRESSION_ALGORITHM
    | capability::QUERY_ATTRIBUTES
    | capability::MULTI_FACTOR_AUTHENTICATION
    | capability::CAPABILITY_EXTENSION;

/// Appends a `HandshakeResponse41` packet to `buf`.
///
/// The authentication response is written using the encoding selected by
/// `capabilities`:
///
/// - `PLUGIN_AUTH_LENENC_CLIENT_DATA`: length-encoded string;
/// - otherwise `SECURE_CONNECTION`: one-byte length followed by the bytes;
/// - otherwise: NUL-terminated string.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when:
///
/// - `PROTOCOL_41` is not set;
/// - an unsupported capability flag is set;
/// - `CONNECT_WITH_DB` and `database` disagree;
/// - `PLUGIN_AUTH` and `auth_plugin_name` disagree;
/// - a protocol string contains NUL;
/// - a secure-connection auth response exceeds 255 bytes; or
/// - the resulting packet requires continuation/splitting.
///
/// On error `buf` is unchanged.
pub fn encode_handshake_response(
    buf: &mut Vec<u8>,
    sequence_id: u8,
    response: &HandshakeResponse<'_>,
) -> Result<()> {
    let capabilities = response.capabilities;
    if capabilities & capability::PROTOCOL_41 == 0 {
        return Err(Error::Protocol(
            "HandshakeResponse41 requires the CLIENT_PROTOCOL_41 capability".into(),
        ));
    }
    let unsupported = capabilities & UNSUPPORTED_CAPABILITIES;
    if unsupported != 0 {
        return Err(Error::Protocol(format!(
            "client capability flags {unsupported:#010x} are not supported by this protocol layer"
        )));
    }

    let wants_database = capabilities & capability::CONNECT_WITH_DB != 0;
    match (wants_database, response.database) {
        (true, None) => {
            return Err(Error::Protocol(
                "CLIENT_CONNECT_WITH_DB is set but no database was supplied".into(),
            ));
        }
        (false, Some(_)) => {
            return Err(Error::Protocol(
                "a database was supplied but CLIENT_CONNECT_WITH_DB is not set".into(),
            ));
        }
        _ => {}
    }
    if response
        .database
        .is_some_and(|database| database.as_bytes().contains(&0))
    {
        return Err(Error::Protocol(
            "HandshakeResponse41 database contains a NUL byte".into(),
        ));
    }

    let wants_plugin = capabilities & capability::PLUGIN_AUTH != 0;
    match (wants_plugin, response.auth_plugin_name) {
        (true, None) => {
            return Err(Error::Protocol(
                "CLIENT_PLUGIN_AUTH is set but no auth plugin name was supplied".into(),
            ));
        }
        (false, Some(_)) => {
            return Err(Error::Protocol(
                "an auth plugin name was supplied but CLIENT_PLUGIN_AUTH is not set".into(),
            ));
        }
        _ => {}
    }
    if response
        .auth_plugin_name
        .is_some_and(|name| name.as_bytes().contains(&0))
    {
        return Err(Error::Protocol(
            "HandshakeResponse41 auth plugin name contains a NUL byte".into(),
        ));
    }
    if response.user.as_bytes().contains(&0) {
        return Err(Error::Protocol(
            "HandshakeResponse41 user contains a NUL byte".into(),
        ));
    }

    let lenenc_auth = capabilities & capability::PLUGIN_AUTH_LENENC_CLIENT_DATA != 0;
    let secure_auth = capabilities & capability::SECURE_CONNECTION != 0;
    if !lenenc_auth && secure_auth && response.auth_response.len() > usize::from(u8::MAX) {
        return Err(Error::Protocol(format!(
            "auth response of {} bytes exceeds the 255-byte secure-connection limit",
            response.auth_response.len()
        )));
    }
    if !lenenc_auth && !secure_auth && response.auth_response.contains(&0) {
        return Err(Error::Protocol(
            "NUL-terminated auth response must not contain a NUL byte".into(),
        ));
    }

    packet(buf, sequence_id, |out| {
        out.extend_from_slice(&capabilities.to_le_bytes());
        out.extend_from_slice(&response.max_packet_size.to_le_bytes());
        out.push(response.character_set);
        out.extend_from_slice(&[0; 23]);
        out.extend_from_slice(response.user.as_bytes());
        out.push(0);

        if lenenc_auth {
            let length = u64::try_from(response.auth_response.len())
                .map_err(|_| Error::Protocol("auth response length does not fit in u64".into()))?;
            write_lenenc_int(out, length)?;
            out.extend_from_slice(response.auth_response);
        } else if secure_auth {
            let length = u8::try_from(response.auth_response.len()).map_err(|_| {
                Error::Protocol(format!(
                    "auth response of {} bytes exceeds the 255-byte secure-connection limit",
                    response.auth_response.len()
                ))
            })?;
            out.push(length);
            out.extend_from_slice(response.auth_response);
        } else {
            out.extend_from_slice(response.auth_response);
            out.push(0);
        }

        if let (true, Some(database)) = (wants_database, response.database) {
            out.extend_from_slice(database.as_bytes());
            out.push(0);
        }
        if let (true, Some(name)) = (wants_plugin, response.auth_plugin_name) {
            out.extend_from_slice(name.as_bytes());
            out.push(0);
        }
        Ok(())
    })
}

/// Appends a MySQL `SSLRequest` packet to `buf`.
///
/// The packet is 32 bytes: capability flags (which must include
/// [`capability::SSL`]), maximum packet size, character set, and 23 reserved
/// zero bytes. The client sends it as sequence `1`; after the TLS handshake it
/// sends the full [`HandshakeResponse`] as sequence `2`.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `capabilities` does not include
/// [`capability::SSL`]. On error `buf` is unchanged.
///
/// # Examples
///
/// ```
/// use ring_orm_mysql::proto::{capability, encode_ssl_request};
///
/// let mut out = Vec::new();
/// encode_ssl_request(&mut out, 1, capability::SSL | capability::PROTOCOL_41, 16_777_215, 45)?;
/// assert_eq!(out.len(), 4 + 32);
/// assert_eq!(out[3], 1);
/// # Ok::<(), ring_orm_mysql::Error>(())
/// ```
pub fn encode_ssl_request(
    buf: &mut Vec<u8>,
    sequence_id: u8,
    capabilities: u32,
    max_packet_size: u32,
    character_set: u8,
) -> Result<()> {
    if capabilities & capability::SSL == 0 {
        return Err(Error::Protocol(
            "SSLRequest requires the CLIENT_SSL capability".into(),
        ));
    }
    packet(buf, sequence_id, |out| {
        out.extend_from_slice(&capabilities.to_le_bytes());
        out.extend_from_slice(&max_packet_size.to_le_bytes());
        out.push(character_set);
        out.extend_from_slice(&[0; 23]);
        Ok(())
    })
}
