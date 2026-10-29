//! Errors reported by the PostgreSQL driver.

use std::error::Error;
use std::fmt;
use std::io;

use crate::config::PgConfigError;

/// A PostgreSQL `ErrorResponse`, decoded from its tagged fields.
///
/// The SQLSTATE is available even when the message text is localised, which is
/// what applications should branch on (for example `23505` = unique violation).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbError {
    /// SQLSTATE code (protocol field `C`).
    pub sqlstate: String,
    /// Severity, `ERROR` or `FATAL` (field `V`, falling back to `S`).
    pub severity: String,
    /// Primary message (field `M`).
    pub message: String,
    /// Optional detail (field `D`).
    pub detail: Option<String>,
    /// Optional hint (field `H`).
    pub hint: Option<String>,
    /// Optional 1-based character position in the query (field `P`).
    pub position: Option<String>,
}

impl DbError {
    /// The five-character SQLSTATE code.
    pub fn sqlstate(&self) -> &str {
        &self.sqlstate
    }

    /// Whether this is a unique violation (`23505`), the most commonly handled
    /// constraint error.
    pub fn is_unique_violation(&self) -> bool {
        self.sqlstate == "23505"
    }
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "postgres {} [{}]: {}",
            self.severity, self.sqlstate, self.message
        )?;
        if let Some(detail) = &self.detail {
            write!(f, " (detail: {detail})")?;
        }
        if let Some(hint) = &self.hint {
            write!(f, " (hint: {hint})")?;
        }
        Ok(())
    }
}

impl Error for DbError {}

impl DbError {
    /// Decode an `ErrorResponse` body into its tagged fields.
    pub(crate) fn from_body(body: &postgres_protocol::message::backend::ErrorResponseBody) -> Self {
        use fallible_iterator::FallibleIterator;

        let mut error = Self::default();
        let mut fields = body.fields();
        // Field iteration only fails on malformed messages; missing or
        // unreadable fields then simply stay at their defaults.
        while let Ok(Some(field)) = fields.next() {
            let value = String::from_utf8_lossy(field.value_bytes()).into_owned();
            match field.type_() {
                // `V` is the non-localised severity and wins when both appear.
                b'V' | b'S' => error.severity = value,
                b'C' => error.sqlstate = value,
                b'M' => error.message = value,
                b'D' => error.detail = Some(value),
                b'H' => error.hint = Some(value),
                b'P' => error.position = Some(value),
                _ => {}
            }
        }
        if error.severity.is_empty() {
            "ERROR".clone_into(&mut error.severity);
        }
        error
    }
}

/// Everything that can go wrong in the driver.
#[derive(Debug)]
pub enum PgError {
    /// The transport failed.
    Io(io::Error),
    /// The server reported an error.
    Db(DbError),
    /// The server spoke something other than the documented protocol, or closed
    /// the connection mid-message.
    Protocol(String),
    /// Authentication could not be completed (bad password, unsupported
    /// mechanism, missing credentials).
    Auth(String),
    /// A parameter could not be serialised.
    Encode(String),
    /// A column value could not be deserialised.
    Decode(String),
    /// The connection configuration is invalid.
    Config(PgConfigError),
}

impl PgError {
    /// The SQLSTATE, when the server rejected the request.
    pub fn sqlstate(&self) -> Option<&str> {
        match self {
            Self::Db(error) => Some(&error.sqlstate),
            _ => None,
        }
    }

    /// Whether the connection can no longer be used.
    ///
    /// Protocol and transport errors poison the connection; a `Db` error does
    /// not, because the server returns to a ready state after reporting it.
    pub fn is_fatal(&self) -> bool {
        matches!(self, Self::Io(_) | Self::Protocol(_))
    }
}

impl From<io::Error> for PgError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<DbError> for PgError {
    fn from(error: DbError) -> Self {
        Self::Db(error)
    }
}

impl From<PgConfigError> for PgError {
    fn from(error: PgConfigError) -> Self {
        Self::Config(error)
    }
}

impl fmt::Display for PgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "postgres transport error: {error}"),
            Self::Db(error) => error.fmt(f),
            Self::Protocol(message) => write!(f, "postgres protocol error: {message}"),
            Self::Auth(message) => write!(f, "postgres authentication failed: {message}"),
            Self::Encode(message) => write!(f, "could not encode a parameter: {message}"),
            Self::Decode(message) => write!(f, "could not decode a column: {message}"),
            Self::Config(error) => write!(f, "invalid postgres configuration: {error}"),
        }
    }
}

impl Error for PgError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Db(error) => Some(error),
            Self::Config(error) => Some(error),
            Self::Protocol(_) | Self::Auth(_) | Self::Encode(_) | Self::Decode(_) => None,
        }
    }
}
