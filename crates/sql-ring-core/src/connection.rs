//! The two traits a database driver implements.
//!
//! The pool knows nothing about sockets, SQL or wire protocols. It only needs
//! to create connections, ask whether one is still healthy, and reset or close
//! it. That is [`Driver`] and [`Connection`].

use std::error::Error;
use std::future::Future;
use std::io;

use crate::Clock;
use crate::io::Io;

/// A single database connection, as seen by the pool.
///
/// The methods are deliberately lifecycle-only. Everything protocol-specific
/// (queries, prepared statements, transactions) lives on the concrete type;
/// [`PoolConnection`](crate::PoolConnection) derefs to it.
pub trait Connection {
    /// The driver's error type.
    type Error: Error + Send + Sync + 'static;

    /// Cheap, synchronous health check.
    ///
    /// Returns `false` when the transport is known to be broken or the
    /// protocol is in an unrecoverable state. The pool discards such a
    /// connection instead of reusing it.
    fn is_usable(&self) -> bool;

    /// Whether the session carries state that must be cleared before reuse.
    ///
    /// For PostgreSQL this means "not in the idle state" – an open or failed
    /// transaction. The check is synchronous and free; the actual cleanup is
    /// [`Connection::reset`], which the pool defers until the connection is
    /// acquired again.
    fn needs_reset(&self) -> bool {
        false
    }

    /// Round-trip liveness probe, used by `test_on_acquire`.
    fn ping(&mut self) -> impl Future<Output = Result<(), Self::Error>>;

    /// Return the session to a clean state.
    ///
    /// Must be safe to call on a connection whose previous statement failed;
    /// on PostgreSQL it rolls back an open transaction.
    fn reset(&mut self) -> impl Future<Output = Result<(), Self::Error>>;

    /// Gracefully close the connection (for example by sending a protocol
    /// `Terminate` message before closing the socket).
    fn close(self) -> impl Future<Output = Result<(), Self::Error>>
    where
        Self: Sized;
}

/// Creates connections and supplies the clock they run on.
///
/// A driver owns its transport factory (host/port, TLS, connector) and its
/// runtime clock, so the pool can stay runtime- and protocol-agnostic.
pub trait Driver {
    /// Error type shared by connecting and by every operation on a
    /// [`Connection`].
    type Error: Error + Send + Sync + 'static;

    /// The connection type this driver produces.
    type Connection: Connection<Error = Self::Error>;

    /// The clock used for timeouts and lifetime checks.
    type Clock: Clock;

    /// The clock this driver uses.
    fn clock(&self) -> &Self::Clock;

    /// Open a new connection.
    ///
    /// Called by the pool only while it holds a slot, so at most `max_size`
    /// calls are in flight at once.
    fn connect(&self) -> impl Future<Output = Result<Self::Connection, Self::Error>>;
}

/// Opens a byte stream to a database server.
///
/// Kept separate from [`Driver`] so that a protocol implementation such as
/// `sql-ring-postgres` stays generic over the transport: a plain TCP connector
/// from `sql-ring-compio` or `sql-ring-tokio-uring` in production, an
/// in-memory pipe in tests, and – later – a TLS wrapper around either.
pub trait Connector {
    /// The stream type this connector produces.
    type Io: Io;

    /// Connect to `address` (conventionally `host:port`).
    fn connect(&self, address: &str) -> impl Future<Output = io::Result<Self::Io>>;
}
