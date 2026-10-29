//! Connection pools for io_uring runtimes, with pluggable database protocols.
//!
//! This crate is the facade: it re-exports the runtime-agnostic engine and,
//! depending on the enabled features, the runtime adapters and the PostgreSQL
//! driver.
//!
//! | feature | brings in |
//! |---|---|
//! | `compio` (default) | [`CompioIo`], [`CompioClock`], [`CompioConnector`] |
//! | `tokio-uring` | `TokioUring*` (Linux only) |
//! | `postgres` | [`pg`] – the PostgreSQL driver |
//!
//! ```ignore
//! use sql_ring::pg::{PgConfig, PgDriver};
//! use sql_ring::{CompioClock, CompioConnector, Pool, PoolConfig};
//!
//! let driver = PgDriver::new(
//!     PgConfig::builder().host("localhost").user("app").build()?,
//!     CompioConnector,
//!     CompioClock,
//! );
//! let pool = Pool::new(driver, PoolConfig::builder().max_size(8).build()?);
//!
//! let rows = pool
//!     .with(async |client| client.query("SELECT 1", &[]).await)
//!     .await?;
//! ```
//!
//! # Where to look
//!
//! * [`Pool`], [`PoolConfig`] – pooling behaviour;
//! * [`Io`], [`Clock`], [`Connection`], [`Driver`], [`Connector`] – the five
//!   traits that make the engine runtime- and protocol-agnostic;
//! * [`pg`] – PostgreSQL: startup, auth, queries, transactions, rows.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub use sql_ring_core::*;

#[cfg(feature = "compio")]
pub use sql_ring_compio::{CompioClock, CompioConnector, CompioIo};

#[cfg(all(feature = "tokio-uring", target_os = "linux"))]
pub use sql_ring_tokio_uring::{TokioUringClock, TokioUringConnector, TokioUringIo};

/// PostgreSQL driver: configuration, connection, queries and rows.
#[cfg(feature = "postgres")]
pub use sql_ring_postgres as pg;
