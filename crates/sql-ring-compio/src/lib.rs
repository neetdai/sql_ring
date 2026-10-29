//! `compio` adapter for `sql-ring`.
//!
//! `compio` is a completion-based, thread-per-core runtime: on Linux it drives
//! `io_uring`, on Windows it drives IOCP. Both use the same buffer-ownership
//! model, which is exactly what [`sql_ring_core::Io`] models.
//!
//! # Thread affinity
//!
//! `compio::net::TcpStream` is `!Send`, so [`CompioIo`] and every pool built on
//! it are `!Send` as well. That is deliberate: the API prevents you from moving
//! a socket to another thread's ring. Create one pool per runtime thread
//! (thread-per-core), or route work to the owning thread with
//! `compio::dispatcher`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod clock;
mod connector;
mod io;

pub use self::clock::CompioClock;
pub use self::connector::CompioConnector;
pub use self::io::CompioIo;
