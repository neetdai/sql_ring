//! PostgreSQL driver for `sql-ring`.
//!
//! The driver speaks PostgreSQL protocol version 3 over any
//! [`Io`](sql_ring_core::Io) stream, so it runs unchanged on `compio`,
//! `tokio-uring` and the in-memory transport used by tests. Wire encoding and
//! value conversion are delegated to `postgres-protocol` and `postgres-types`,
//! the I/O-free crates that power `tokio-postgres`; only the request/response
//! state machine belongs to this crate.
//!
//! # Scope
//!
//! Implemented: startup, trust/cleartext/MD5/SCRAM-SHA-256 authentication,
//! simple queries, extended queries with binary parameters and typed rows,
//! transactions with pool-safe rollback, parameters/notices, SQLSTATE errors,
//! graceful `Terminate`.
//!
//! Not implemented: TLS (wrap the [`Connector`](sql_ring_core::Connector)
//! instead – nothing above the transport needs to change), `COPY`,
//! `LISTEN`/`NOTIFY`, pipelining, and named prepared statements (the driver
//! re-parses the unnamed statement; it caches only parameter types).
//!
//! # Example
//!
//! ```ignore
//! use sql_ring_postgres::{PgClient, PgConfig};
//!
//! let rows = client.query("SELECT id, name FROM users WHERE id = $1", &[&42i32]).await?;
//! let (id, name): (i32, String) = (rows.rows()[0].get(0)?, rows.rows()[0].get(1)?);
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod auth;
mod client;
mod config;
mod driver;
mod error;
mod row;
mod stream;

pub use self::client::{PgClient, Transaction, TransactionStatus};
pub use self::config::{PgConfig, PgConfigBuilder, PgConfigError};
pub use self::driver::PgDriver;
pub use self::error::{DbError, PgError};
pub use self::row::{Column, QueryResult, Row};

/// Value conversion traits and types, re-exported so callers do not need a
/// direct `postgres-types` dependency.
pub mod types {
    pub use postgres_types::{FromSql, ToSql, Type};
}
