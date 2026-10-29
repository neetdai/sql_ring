//! The compio runtime clock.

use std::future::Future;
use std::time::{Duration, Instant};

use sql_ring_core::Clock;

/// The clock of the current compio runtime.
///
/// `now` is `std::time::Instant` (monotonic on every supported platform) and
/// `sleep` is `compio::time::sleep`, which is driven by the runtime's timer
/// wheel rather than by a separate thread.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompioClock;

impl Clock for CompioClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> {
        compio::time::sleep(duration)
    }
}
