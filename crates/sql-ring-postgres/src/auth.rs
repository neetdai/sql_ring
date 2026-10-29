//! Startup and authentication.
//!
//! The exchange is a small state machine over backend messages: the server may
//! ask for cleartext, MD5 or SASL/SCRAM-SHA-256, and settles into
//! `ReadyForQuery` once the session is usable.

use std::collections::HashMap;

use fallible_iterator::FallibleIterator;
use postgres_protocol::authentication::md5_hash;
use postgres_protocol::authentication::sasl::{ChannelBinding, SCRAM_SHA_256, ScramSha256};
use postgres_protocol::message::backend::Message;
use postgres_protocol::message::frontend;
use sql_ring_core::Io;

use crate::config::PgConfig;
use crate::error::{DbError, PgError};
use crate::stream::PgStream;

/// Session state recovered from the startup exchange.
pub(crate) struct Startup {
    pub(crate) parameters: HashMap<String, String>,
    pub(crate) backend_key: Option<(i32, i32)>,
    pub(crate) status: u8,
}

/// Run the `StartupMessage`/authentication exchange.
///
/// TLS is not negotiated in this version: the startup message is sent directly
/// on the transport. A TLS-capable [`Connector`](sql_ring_core::Connector)
/// could wrap the stream and send `SSLRequest` first; nothing above this layer
/// needs to change.
// A single flat state machine is easier to follow than a call graph here; the
// length comes from listing every message the server may send.
#[allow(clippy::too_many_lines)]
pub(crate) async fn startup<I: Io>(
    stream: &mut PgStream<I>,
    config: &PgConfig,
) -> Result<Startup, PgError> {
    let mut parameters = vec![
        ("user", config.user()),
        (
            "database",
            config.database().unwrap_or_else(|| config.user()),
        ),
        ("client_encoding", "UTF8"),
        ("application_name", config.application_name()),
    ];
    if let Some(options) = config.options() {
        parameters.push(("options", options));
    }
    stream
        .send(|buffer| frontend::startup_message(parameters, buffer).map_err(PgError::from))
        .await?;

    let mut session = Startup {
        parameters: HashMap::new(),
        backend_key: None,
        status: b'I',
    };
    let mut scram: Option<ScramSha256> = None;

    loop {
        match stream.read_message().await? {
            Message::AuthenticationOk | Message::NoticeResponse(_) => {}
            Message::AuthenticationCleartextPassword => {
                let password = require_password(config)?;
                stream
                    .send(|buffer| {
                        frontend::password_message(password.as_bytes(), buffer)
                            .map_err(PgError::from)
                    })
                    .await?;
            }
            Message::AuthenticationMd5Password(body) => {
                let password = require_password(config)?;
                let hash = md5_hash(config.user().as_bytes(), password.as_bytes(), body.salt());
                stream
                    .send(|buffer| {
                        frontend::password_message(hash.as_bytes(), buffer).map_err(PgError::from)
                    })
                    .await?;
            }
            Message::AuthenticationSasl(body) => {
                let password = require_password(config)?;
                let mut mechanisms = body.mechanisms();
                let mut offers_scram = false;
                while let Some(mechanism) = mechanisms
                    .next()
                    .map_err(|error| PgError::Protocol(error.to_string()))?
                {
                    if mechanism == SCRAM_SHA_256 {
                        offers_scram = true;
                    }
                }
                if !offers_scram {
                    return Err(PgError::Auth(
                        "the server does not offer SCRAM-SHA-256".to_owned(),
                    ));
                }
                let client = ScramSha256::new(password.as_bytes(), ChannelBinding::unsupported());
                stream
                    .send(|buffer| {
                        frontend::sasl_initial_response(SCRAM_SHA_256, client.message(), buffer)
                            .map_err(PgError::from)
                    })
                    .await?;
                scram = Some(client);
            }
            Message::AuthenticationSaslContinue(body) => {
                let client = scram.as_mut().ok_or_else(|| {
                    PgError::Protocol("SASL continuation without an initial response".to_owned())
                })?;
                client
                    .update(body.data())
                    .map_err(|error| PgError::Auth(error.to_string()))?;
                stream
                    .send(|buffer| {
                        frontend::sasl_response(client.message(), buffer).map_err(PgError::from)
                    })
                    .await?;
            }
            Message::AuthenticationSaslFinal(body) => {
                let client = scram.as_mut().ok_or_else(|| {
                    PgError::Protocol("SASL final message without a continuation".to_owned())
                })?;
                client
                    .finish(body.data())
                    .map_err(|error| PgError::Auth(error.to_string()))?;
            }
            Message::ParameterStatus(body) => {
                session.parameters.insert(
                    body.name()
                        .map_err(|error| PgError::Protocol(error.to_string()))?
                        .to_owned(),
                    body.value()
                        .map_err(|error| PgError::Protocol(error.to_string()))?
                        .to_owned(),
                );
            }
            Message::BackendKeyData(body) => {
                session.backend_key = Some((body.process_id(), body.secret_key()));
            }
            Message::ErrorResponse(body) => return Err(DbError::from_body(&body).into()),
            Message::ReadyForQuery(body) => {
                session.status = body.status();
                return Ok(session);
            }
            _ => {
                return Err(PgError::Protocol(
                    "unexpected message during authentication".to_owned(),
                ));
            }
        }
    }
}

fn require_password(config: &PgConfig) -> Result<&str, PgError> {
    config.password().ok_or_else(|| {
        PgError::Auth("the server asked for a password but none is configured".to_owned())
    })
}
