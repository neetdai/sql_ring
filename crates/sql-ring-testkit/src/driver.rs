//! A driver that produces in-memory connections and counts lifecycle calls.

use std::cell::Cell;
use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sql_ring_core::{Clock, Connection, Driver};

use crate::ManualClock;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Everything a [`MockDriver`] can fail with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockError {
    /// The driver was told to fail the next connection attempts.
    Connect,
    /// The connection was told to fail its next ping.
    Ping,
    /// The connection was told to fail its next reset.
    Reset,
}

impl fmt::Display for MockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect => f.write_str("mock connect failure"),
            Self::Ping => f.write_str("mock ping failure"),
            Self::Reset => f.write_str("mock reset failure"),
        }
    }
}

impl std::error::Error for MockError {}

#[derive(Debug)]
struct MockState {
    connects: AtomicUsize,
    closes: AtomicUsize,
    pings: AtomicUsize,
    resets: AtomicUsize,
    next_id: AtomicUsize,
    connect_failures: AtomicUsize,
    ping_failures: AtomicUsize,
    reset_failures: AtomicUsize,
    connect_delay: Mutex<Option<Duration>>,
}

impl MockState {
    fn new() -> Self {
        Self {
            connects: AtomicUsize::new(0),
            closes: AtomicUsize::new(0),
            pings: AtomicUsize::new(0),
            resets: AtomicUsize::new(0),
            next_id: AtomicUsize::new(0),
            connect_failures: AtomicUsize::new(0),
            ping_failures: AtomicUsize::new(0),
            reset_failures: AtomicUsize::new(0),
            connect_delay: Mutex::new(None),
        }
    }

    /// Consume one injected failure, if any are left.
    ///
    /// A manual compare-exchange loop keeps this MSRV-friendly: the newer
    /// `try_update`/`fetch_update` naming differs between toolchains.
    fn take_failure(counter: &AtomicUsize) -> bool {
        let mut remaining = counter.load(Ordering::Relaxed);
        loop {
            if remaining == 0 {
                return false;
            }
            match counter.compare_exchange_weak(
                remaining,
                remaining - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => remaining = actual,
            }
        }
    }
}

/// A [`Driver`] for deterministic pool tests.
#[derive(Clone, Debug)]
pub struct MockDriver {
    clock: ManualClock,
    state: Arc<MockState>,
}

impl MockDriver {
    /// Create a driver driven by `clock`.
    pub fn new(clock: ManualClock) -> Self {
        Self {
            clock,
            state: Arc::new(MockState::new()),
        }
    }

    /// The clock this driver uses.
    pub fn clock(&self) -> &ManualClock {
        &self.clock
    }

    /// Make the next `count` connection attempts fail.
    pub fn fail_next_connects(&self, count: usize) {
        self.state.connect_failures.store(count, Ordering::Relaxed);
    }

    /// Make the next `count` pings fail (and mark those connections broken).
    pub fn fail_next_pings(&self, count: usize) {
        self.state.ping_failures.store(count, Ordering::Relaxed);
    }

    /// Make the next `count` resets fail (and mark those connections broken).
    pub fn fail_next_resets(&self, count: usize) {
        self.state.reset_failures.store(count, Ordering::Relaxed);
    }

    /// Make every connection attempt sleep for `delay` first.
    pub fn set_connect_delay(&self, delay: Option<Duration>) {
        *lock(&self.state.connect_delay) = delay;
    }

    /// Successful connections created so far.
    pub fn connects(&self) -> usize {
        self.state.connects.load(Ordering::Relaxed)
    }

    /// Connections gracefully closed with [`Connection::close`].
    pub fn closes(&self) -> usize {
        self.state.closes.load(Ordering::Relaxed)
    }

    /// Pings issued so far.
    pub fn pings(&self) -> usize {
        self.state.pings.load(Ordering::Relaxed)
    }

    /// Resets issued so far.
    pub fn resets(&self) -> usize {
        self.state.resets.load(Ordering::Relaxed)
    }
}

impl Driver for MockDriver {
    type Error = MockError;
    type Connection = MockConnection;
    type Clock = ManualClock;

    fn clock(&self) -> &Self::Clock {
        &self.clock
    }

    async fn connect(&self) -> Result<Self::Connection, Self::Error> {
        let delay = *lock(&self.state.connect_delay);
        if let Some(delay) = delay {
            self.clock.sleep(delay).await;
        }
        if MockState::take_failure(&self.state.connect_failures) {
            return Err(MockError::Connect);
        }
        self.state.connects.fetch_add(1, Ordering::Relaxed);
        let id = self.state.next_id.fetch_add(1, Ordering::Relaxed);
        Ok(MockConnection {
            id,
            state: Arc::clone(&self.state),
            usable: Cell::new(true),
            dirty: Cell::new(false),
        })
    }
}

/// An in-memory connection that records what the pool does to it.
#[derive(Debug)]
pub struct MockConnection {
    id: usize,
    state: Arc<MockState>,
    usable: Cell<bool>,
    dirty: Cell<bool>,
}

impl MockConnection {
    /// Creation order, starting at zero.
    pub fn id(&self) -> usize {
        self.id
    }

    /// Simulate a transport failure; the pool must discard the connection.
    pub fn break_transport(&self) {
        self.usable.set(false);
    }

    /// Simulate a session that is not in an idle state.
    pub fn set_dirty(&self) {
        self.dirty.set(true);
    }
}

// The lifecycle methods return futures (the trait is async) but this fake has
// nothing to await: a mock must not hide scheduling behind its futures.
impl Connection for MockConnection {
    type Error = MockError;

    fn is_usable(&self) -> bool {
        self.usable.get()
    }

    fn needs_reset(&self) -> bool {
        self.dirty.get()
    }

    fn ping(&mut self) -> impl Future<Output = Result<(), Self::Error>> {
        self.state.pings.fetch_add(1, Ordering::Relaxed);
        let failed = MockState::take_failure(&self.state.ping_failures);
        if failed {
            self.usable.set(false);
        }
        std::future::ready(if failed { Err(MockError::Ping) } else { Ok(()) })
    }

    fn reset(&mut self) -> impl Future<Output = Result<(), Self::Error>> {
        self.state.resets.fetch_add(1, Ordering::Relaxed);
        let failed = MockState::take_failure(&self.state.reset_failures);
        if failed {
            self.usable.set(false);
            return std::future::ready(Err(MockError::Reset));
        }
        self.dirty.set(false);
        std::future::ready(Ok(()))
    }

    fn close(self) -> impl Future<Output = Result<(), Self::Error>> {
        self.state.closes.fetch_add(1, Ordering::Relaxed);
        std::future::ready(Ok(()))
    }
}
