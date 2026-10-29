//! Time and sleeping.
//!
//! The pool never calls [`std::time::Instant::now`] or a runtime's `sleep`
//! directly: everything goes through [`Clock`]. Production code plugs in the
//! io_uring runtime's clock; tests plug in a manual clock and never sleep.
//!
//! `sleep` returns `impl Future` (RPITIT) rather than an associated type, so a
//! runtime whose sleep is an `async fn` – `compio` and `tokio-uring` both are –
//! can implement this trait without boxing.

use std::future::Future;
use std::time::{Duration, Instant};

/// The clock (and sleeper) used by a [`Driver`](crate::Driver) and its pool.
///
/// Implementations are provided by the runtime crates
/// (`sql-ring-compio`, `sql-ring-tokio-uring`) and by `sql-ring-testkit`.
pub trait Clock {
    /// The current instant.
    fn now(&self) -> Instant;

    /// Sleep for `duration`.
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()>;
}
