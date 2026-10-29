//! A clock that only moves when the test says so.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use sql_ring_core::Clock;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
struct Inner {
    now: Instant,
    next_id: u64,
    timers: BTreeMap<u64, (Instant, Waker)>,
}

/// A manually advanced clock for deterministic timeout tests.
///
/// Cloning yields another handle to the same clock, which is how a test
/// advances time while the pool is awaiting inside a task.
#[derive(Clone, Debug)]
pub struct ManualClock {
    inner: Arc<Mutex<Inner>>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self::new()
    }
}

impl ManualClock {
    /// Create a clock starting at an arbitrary instant.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                now: Instant::now(),
                next_id: 0,
                timers: BTreeMap::new(),
            })),
        }
    }

    /// Move time forward, waking every sleep whose deadline is now due.
    pub fn advance(&self, duration: Duration) {
        let due: Vec<Waker> = {
            let mut inner = lock(&self.inner);
            inner.now += duration;
            let now = inner.now;
            let expired: Vec<u64> = inner
                .timers
                .iter()
                .filter(|(_, (deadline, _))| *deadline <= now)
                .map(|(id, _)| *id)
                .collect();
            expired
                .into_iter()
                .filter_map(|id| inner.timers.remove(&id).map(|(_, waker)| waker))
                .collect()
        };
        for waker in due {
            waker.wake();
        }
    }

    /// How many sleeps are registered and not yet completed.
    pub fn pending_sleeps(&self) -> usize {
        lock(&self.inner).timers.len()
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        lock(&self.inner).now
    }

    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> {
        ManualSleep {
            clock: self.clone(),
            deadline: self.now() + duration,
            id: None,
            done: false,
        }
    }
}

/// The future returned by [`ManualClock`]'s [`Clock::sleep`].
#[derive(Debug)]
pub struct ManualSleep {
    clock: ManualClock,
    deadline: Instant,
    id: Option<u64>,
    done: bool,
}

impl Future for ManualSleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.get_mut();
        if this.done {
            return Poll::Ready(());
        }
        let mut inner = lock(&this.clock.inner);
        if inner.now >= this.deadline {
            if let Some(id) = this.id.take() {
                inner.timers.remove(&id);
            }
            this.done = true;
            return Poll::Ready(());
        }
        if let Some(id) = this.id {
            if let Some(entry) = inner.timers.get_mut(&id) {
                entry.1.clone_from(cx.waker());
            }
        } else {
            let id = inner.next_id;
            inner.next_id += 1;
            inner.timers.insert(id, (this.deadline, cx.waker().clone()));
            this.id = Some(id);
        }
        Poll::Pending
    }
}

impl Drop for ManualSleep {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            lock(&self.clock.inner).timers.remove(&id);
        }
    }
}
