//! The tokio-uring runtime clock.

use std::future::Future;
use std::time::{Duration, Instant};

use sql_ring_core::Clock;

/// The clock of the running `tokio-uring` runtime.
///
/// `tokio_uring::start` builds a current-thread tokio runtime with
/// `enable_all()`, so tokio's timer driver is available and `time::sleep` is
/// driven by the same runtime that owns the ring.
#[derive(Debug, Clone, Copy, Default)]
pub struct TokioUringClock;

impl Clock for TokioUringClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> {
        tokio::time::sleep(duration)
    }
}
