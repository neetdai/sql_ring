//! Runtime-agnostic connection pool engine for completion-based (io_uring) databases.
//!
//! `sql-ring-core` contains the parts of a database client that do not depend on
//! the runtime or on the wire protocol:
//!
//! * [`io`] – a completion-based byte stream ([`Io`]) and a buffered wrapper
//!   ([`Buffered`]) that both io_uring runtimes can implement directly;
//! * [`clock`] – the only source of time and sleeping, so pool behaviour is
//!   deterministic in tests;
//! * [`connection`] – the two traits a database driver implements
//!   ([`Connection`], [`Driver`]);
//! * [`Semaphore`] – the fair FIFO primitive used by the pool;
//! * [`Pool`] – fair, bounded, self-healing connection pooling.
//!
//! Nothing here requires `Send`: the io_uring runtimes in scope are
//! thread-per-core and their sockets are `!Send`. When a driver's connection
//! *is* `Send`, `Send`-ness propagates through the pool automatically.
//!
//! # Design in one paragraph
//!
//! A [`Pool`] holds at most `max_size` live connections, guarded by a fair
//! FIFO [`Semaphore`]. Acquisition either reuses an idle connection (after
//! checking its age, lifetime, health and session state) or creates a new one.
//! Release is synchronous: the [`PoolConnection`] guard decides whether the
//! connection can be reused, marks it for a deferred `reset`, and hands it
//! back. No background task is required by the core.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![warn(rust_2018_idioms)]

mod clock;
mod connection;
pub mod io;
mod pool;
mod sync;

pub use crate::clock::Clock;
pub use crate::connection::{Connection, Connector, Driver};
pub use crate::io::{BufResult, Buffered, Io};
pub use crate::pool::{
    ConfigError, Pool, PoolConfig, PoolConfigBuilder, PoolConnection, PoolError, PoolStats,
    PooledError, ReuseStrategy,
};
pub use crate::sync::{Acquire, Permit, Semaphore};

/// Lock a mutex, recovering from poisoning instead of propagating it.
pub(crate) use crate::sync::lock;
