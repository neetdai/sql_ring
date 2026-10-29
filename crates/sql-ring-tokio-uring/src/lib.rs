//! `tokio-uring` adapter for `sql-ring` (Linux only).
//!
//! `tokio-uring` runs a current-thread tokio runtime and drives io_uring from
//! it. Its resource types are `!Send`, so – like the compio adapter – this
//! adapter keeps everything on the owning thread.
//!
//! The crate compiles to an empty library on non-Linux targets: the dependency
//! is target gated in `Cargo.toml`, so a Windows/macOS workspace build succeeds
//! while the adapter is only usable where `io_uring` exists.

#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod clock;
mod connector;
mod io;

pub use self::clock::TokioUringClock;
pub use self::connector::TokioUringConnector;
pub use self::io::TokioUringIo;
