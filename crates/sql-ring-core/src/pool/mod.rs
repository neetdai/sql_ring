//! The pool itself: a fair, bounded, self-healing cache of connections.
//!
//! # Lifecycle of one slot
//!
//! ```text
//!            acquire (holds a permit)                release (guard dropped)
//!   ┌───────────────────────────────────────┐   ┌──────────────────────────┐
//!   │ idle? ──no──▶ create via Driver       │   │ usable? ──no──▶ discard  │
//!   │   │                                   │   │   │                      │
//!   │   yes                                 │   │   yes                    │
//!   │   ▼                                   │   │   ▼                      │
//!   │ expired / unusable ──▶ discard, retry │   │ mark needs_reset if dirty│
//!   │   │                                   │   │ push to idle queue       │
//!   │   ▼                                   │   │ drop permit (wake next)  │
//!   │ (deferred) reset + optional ping      │   └──────────────────────────┘
//!   │   │                                   │
//!   │   ▼                                   │
//!   │ hand out to caller                    │
//!   └───────────────────────────────────────┘
//! ```
//!
//! Nothing here spawns a task. Expensive maintenance (reset, ping, expiry)
//! happens lazily on the acquire path, so the pool works on a thread-per-core
//! io_uring runtime without a spawner, and releases are O(1) and synchronous.

mod config;
mod connection;
mod error;
mod stats;

use std::collections::VecDeque;
use std::ops::AsyncFnOnce;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use self::config::{ConfigError, PoolConfig, PoolConfigBuilder, ReuseStrategy};
pub use self::connection::PoolConnection;
pub use self::error::{PoolError, PooledError};
pub use self::stats::PoolStats;
use crate::sync::Semaphore;
use crate::{Clock, Connection, Driver, lock};

/// A pool of database connections.
///
/// Cloning a `Pool` is cheap and yields another handle to the same pool.
/// A pool is `Send` and `Sync` exactly when its driver is: on thread-per-core
/// runtimes (`compio`, `tokio-uring`) it stays on the thread that owns the ring.
pub struct Pool<D: Driver> {
    inner: Arc<PoolInner<D>>,
}

impl<D: Driver> Clone for Pool<D> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<D: Driver> std::fmt::Debug for Pool<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool")
            .field("stats", &self.stats())
            .finish()
    }
}

/// Shared state behind every [`Pool`] handle.
pub(crate) struct PoolInner<D: Driver> {
    driver: D,
    config: PoolConfig,
    state: Mutex<State<D::Connection>>,
    permits: Semaphore,
    stats: Stats,
}

/// Guarded pool state: the idle queue and the closed flag.
pub(crate) struct State<C> {
    idle: VecDeque<Idle<C>>,
    closed: bool,
}

/// One idle connection plus the timestamps the pool reasons about.
// `idle_since` is the clearest name for "when this connection became idle";
// the pedantic lint only sees the shared prefix with the struct name.
#[allow(clippy::struct_field_names)]
pub(crate) struct Idle<C> {
    conn: C,
    created_at: Instant,
    idle_since: Instant,
    needs_reset: bool,
}

/// Counters read without taking the state lock.
struct Stats {
    in_use: AtomicUsize,
    created: AtomicU64,
    closed: AtomicU64,
    timeouts: AtomicU64,
}

impl<D: Driver> Pool<D> {
    /// Create a pool around `driver`.
    ///
    /// `config` is normally produced by [`PoolConfig::builder`], which
    /// validates it; a hand-built [`PoolConfig`] can only be obtained through
    /// this crate, so it is always valid.
    pub fn new(driver: D, config: PoolConfig) -> Self {
        Self {
            inner: Arc::new(PoolInner {
                driver,
                permits: Semaphore::new(config.max_size),
                config,
                state: Mutex::new(State {
                    idle: VecDeque::new(),
                    closed: false,
                }),
                stats: Stats {
                    in_use: AtomicUsize::new(0),
                    created: AtomicU64::new(0),
                    closed: AtomicU64::new(0),
                    timeouts: AtomicU64::new(0),
                },
            }),
        }
    }

    /// The configuration this pool was built with.
    pub fn config(&self) -> &PoolConfig {
        &self.inner.config
    }

    /// The driver backing this pool.
    pub fn driver(&self) -> &D {
        &self.inner.driver
    }

    /// Whether [`Pool::close`] has been called.
    pub fn is_closed(&self) -> bool {
        lock(&self.inner.state).closed
    }

    /// Take a connection, waiting up to `acquire_timeout`.
    ///
    /// Reuses an idle connection when one is healthy, otherwise creates a new
    /// one. The returned guard returns the connection to the pool when
    /// dropped.
    ///
    /// # Errors
    ///
    /// * [`PoolError::TimedOut`] – `acquire_timeout` elapsed;
    /// * [`PoolError::Closed`] – the pool was closed while waiting;
    /// * [`PoolError::Connect`] – the driver failed to create a connection.
    ///
    /// # Cancellation
    ///
    /// Dropping the returned future is safe: a slot that was already granted
    /// is handed to the next waiter, not leaked.
    pub async fn acquire(&self) -> Result<PoolConnection<D>, PoolError<D::Error>> {
        let Some(timeout) = self.inner.config.acquire_timeout else {
            return self.acquire_inner().await;
        };
        let sleep = self.inner.driver.clock().sleep(timeout);
        let acquire = self.acquire_inner();
        futures_util::pin_mut!(acquire, sleep);
        match futures_util::future::select(acquire, sleep).await {
            futures_util::future::Either::Left((result, _)) => result,
            futures_util::future::Either::Right(((), _)) => {
                self.inner.stats.timeouts.fetch_add(1, Ordering::Relaxed);
                Err(PoolError::TimedOut)
            }
        }
    }

    /// Take an *already idle* connection without waiting or doing I/O.
    ///
    /// Returns `None` when the pool would have to create, reset or ping a
    /// connection – that is, when `test_on_acquire` is enabled this always
    /// returns `None` for a dirty connection. Use [`Pool::acquire`] for the
    /// general case.
    pub fn try_acquire(&self) -> Option<PoolConnection<D>> {
        let permit = self.inner.permits.try_acquire()?;
        let idle = {
            let mut state = lock(&self.inner.state);
            if state.closed {
                return None;
            }
            state.take_idle(self.inner.config.reuse)?
        };
        let now = self.inner.driver.clock().now();
        let expired = self.is_expired(&idle, now);
        if expired || !idle.conn.is_usable() {
            self.discard(idle.conn);
            return None;
        }
        if self.inner.config.test_on_acquire || idle.needs_reset || idle.conn.needs_reset() {
            // Cannot prepare the connection synchronously: put it back.
            lock(&self.inner.state).idle.push_back(idle);
            return None;
        }

        self.inner.stats.in_use.fetch_add(1, Ordering::Relaxed);
        let created_at = idle.created_at;
        let conn = idle.conn;
        Some(PoolConnection::new(
            Arc::clone(&self.inner),
            conn,
            created_at,
            permit,
            false,
        ))
    }

    /// Acquire a connection, run `operation` with it, then return it.
    ///
    /// `operation` is an async closure ([`AsyncFnOnce`], stable since Rust
    /// 1.85), which lets it borrow the connection across an `await`:
    ///
    /// ```ignore
    /// let rows = pool
    ///     .with(async |conn| conn.query("SELECT 1", &[]).await)
    ///     .await?;
    /// ```
    ///
    /// The error type keeps pool failures and operation failures apart:
    /// [`PooledError::Pool`] and [`PooledError::Operation`].
    ///
    /// # Errors
    ///
    /// Returns [`PooledError::Pool`] when no connection could be acquired and
    /// [`PooledError::Operation`] when the closure fails.
    pub async fn with<T, E, F>(&self, operation: F) -> Result<T, PooledError<D::Error, E>>
    where
        F: AsyncFnOnce(&mut D::Connection) -> Result<T, E>,
    {
        let mut connection = self.acquire().await.map_err(PooledError::Pool)?;
        operation(&mut connection)
            .await
            .map_err(PooledError::Operation)
    }

    /// Current counters.
    pub fn stats(&self) -> PoolStats {
        let state = lock(&self.inner.state);
        let idle = state.idle.len();
        let in_use = self.inner.stats.in_use.load(Ordering::Relaxed);
        let max_size = self.inner.config.max_size;
        let closed = state.closed;
        let waiters = self.inner.permits.waiter_count();
        PoolStats {
            max_size,
            size: idle + in_use,
            idle,
            in_use,
            waiters,
            created_total: self.inner.stats.created.load(Ordering::Relaxed),
            closed_total: self.inner.stats.closed.load(Ordering::Relaxed),
            timeouts_total: self.inner.stats.timeouts.load(Ordering::Relaxed),
            closed,
        }
    }

    /// Close the pool.
    ///
    /// Idle connections are dropped immediately, waiters are released with
    /// [`PoolError::Closed`], and connections that are still checked out are
    /// dropped when their guards go away. Closing an already closed pool is a
    /// no-op.
    pub fn close(&self) {
        let (idle, already_closed) = {
            let mut state = lock(&self.inner.state);
            if state.closed {
                (VecDeque::new(), true)
            } else {
                state.closed = true;
                (std::mem::take(&mut state.idle), false)
            }
        };
        if already_closed {
            return;
        }
        self.inner.permits.close();
        let dropped = idle.len() as u64;
        drop(idle);
        self.inner
            .stats
            .closed
            .fetch_add(dropped, Ordering::Relaxed);
    }

    /// Evict expired connections and create enough to reach `min_idle`.
    ///
    /// Safe to call at any time; a typical deployment calls it from a timer
    /// (`Pool::run_maintenance`) or after a burst of traffic. Failing to create
    /// a connection does not close the pool – the error is reported and the
    /// next call retries.
    ///
    /// # Errors
    ///
    /// [`PoolError::Closed`] when the pool was closed, [`PoolError::Connect`]
    /// when a top-up connection could not be created.
    pub async fn maintain(&self) -> Result<(), PoolError<D::Error>> {
        self.evict_expired();
        self.top_up().await
    }

    /// Run [`Pool::maintain`] forever, sleeping `interval` between rounds.
    ///
    /// Returns when the pool is closed. Spawn this on the runtime of your
    /// choice; the core never spawns tasks by itself.
    pub async fn run_maintenance(&self, interval: Duration) {
        loop {
            if self.maintain().await.is_err() && self.is_closed() {
                return;
            }
            self.inner.driver.clock().sleep(interval).await;
        }
    }

    // ----- internals -----------------------------------------------------

    async fn acquire_inner(&self) -> Result<PoolConnection<D>, PoolError<D::Error>> {
        let Some(permit) = self.inner.permits.acquire().await else {
            return Err(PoolError::Closed);
        };

        // Try idle connections until one survives inspection.
        loop {
            let idle = {
                let mut state = lock(&self.inner.state);
                if state.closed {
                    return Err(PoolError::Closed);
                }
                state.take_idle(self.inner.config.reuse)
            };
            let Some(idle) = idle else {
                break;
            };
            if let Some((conn, created_at)) = self.prepare(idle).await {
                self.inner.stats.in_use.fetch_add(1, Ordering::Relaxed);
                return Ok(PoolConnection::new(
                    Arc::clone(&self.inner),
                    conn,
                    created_at,
                    permit,
                    false,
                ));
            }
        }

        // Nothing reusable: create a fresh connection while holding the slot.
        match self.inner.driver.connect().await {
            Ok(conn) => {
                let created_at = self.inner.driver.clock().now();
                self.inner.stats.created.fetch_add(1, Ordering::Relaxed);
                self.inner.stats.in_use.fetch_add(1, Ordering::Relaxed);
                Ok(PoolConnection::new(
                    Arc::clone(&self.inner),
                    conn,
                    created_at,
                    permit,
                    false,
                ))
            }
            Err(error) => Err(PoolError::Connect(error)),
        }
    }

    /// Inspect an idle connection; `None` means "discarded, try again".
    async fn prepare(&self, mut idle: Idle<D::Connection>) -> Option<(D::Connection, Instant)> {
        let now = self.inner.driver.clock().now();
        if self.is_expired(&idle, now) || !idle.conn.is_usable() {
            self.discard(idle.conn);
            return None;
        }
        if (idle.needs_reset || idle.conn.needs_reset()) && idle.conn.reset().await.is_err() {
            self.discard(idle.conn);
            return None;
        }
        if self.inner.config.test_on_acquire && idle.conn.ping().await.is_err() {
            self.discard(idle.conn);
            return None;
        }
        Some((idle.conn, idle.created_at))
    }

    fn is_expired(&self, idle: &Idle<D::Connection>, now: Instant) -> bool {
        let config = &self.inner.config;
        let too_old = config
            .max_lifetime
            .is_some_and(|max| now.saturating_duration_since(idle.created_at) >= max);
        let too_idle = config
            .idle_timeout
            .is_some_and(|max| now.saturating_duration_since(idle.idle_since) >= max);
        too_old || too_idle
    }

    fn discard(&self, conn: D::Connection) {
        self.inner.stats.closed.fetch_add(1, Ordering::Relaxed);
        drop(conn);
    }

    fn evict_expired(&self) {
        let now = self.inner.driver.clock().now();
        let mut expired = Vec::new();
        {
            let mut state = lock(&self.inner.state);
            let mut kept = VecDeque::with_capacity(state.idle.len());
            while let Some(idle) = state.idle.pop_front() {
                if self.is_expired(&idle, now) || !idle.conn.is_usable() {
                    expired.push(idle.conn);
                } else {
                    kept.push_back(idle);
                }
            }
            state.idle = kept;
        }
        if expired.is_empty() {
            return;
        }
        self.inner
            .stats
            .closed
            .fetch_add(expired.len() as u64, Ordering::Relaxed);
        drop(expired);
    }

    async fn top_up(&self) -> Result<(), PoolError<D::Error>> {
        loop {
            {
                let state = lock(&self.inner.state);
                if state.closed {
                    return Err(PoolError::Closed);
                }
                let in_use = self.inner.stats.in_use.load(Ordering::Relaxed);
                if state.idle.len() >= self.inner.config.min_idle
                    || state.idle.len() + in_use >= self.inner.config.max_size
                {
                    return Ok(());
                }
            }
            let Some(permit) = self.inner.permits.try_acquire() else {
                // Waiters come first; the next maintain round can top up.
                return Ok(());
            };
            let conn = match self.inner.driver.connect().await {
                Ok(conn) => conn,
                Err(error) => return Err(PoolError::Connect(error)),
            };
            self.inner.stats.created.fetch_add(1, Ordering::Relaxed);
            let now = self.inner.driver.clock().now();
            let mut state = lock(&self.inner.state);
            if state.closed {
                drop(state);
                self.discard(conn);
                return Err(PoolError::Closed);
            }
            state.idle.push_back(Idle {
                conn,
                created_at: now,
                idle_since: now,
                needs_reset: false,
            });
            drop(state);
            drop(permit);
        }
    }
}

impl<C> State<C> {
    fn take_idle(&mut self, strategy: ReuseStrategy) -> Option<Idle<C>> {
        match strategy {
            ReuseStrategy::Lifo => self.idle.pop_back(),
            ReuseStrategy::Fifo => self.idle.pop_front(),
        }
    }
}

impl<D: Driver> PoolInner<D> {
    /// Account for a connection going back to the idle queue.
    pub(crate) fn note_released(&self) {
        self.stats.in_use.fetch_sub(1, Ordering::Relaxed);
    }

    /// Account for connections that were destroyed.
    pub(crate) fn note_closed(&self, count: u64) {
        self.stats.closed.fetch_add(count, Ordering::Relaxed);
    }
}
