//! A snapshot of pool counters.

/// Point-in-time view of a pool, cheap to collect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PoolStats {
    /// Configured maximum number of live connections.
    pub max_size: usize,
    /// Live connections: `idle + in_use`.
    pub size: usize,
    /// Connections sitting in the idle queue.
    pub idle: usize,
    /// Connections currently checked out or being created under a permit.
    pub in_use: usize,
    /// Tasks waiting for a connection.
    pub waiters: usize,
    /// Connections created since the pool was built.
    pub created_total: u64,
    /// Connections destroyed since the pool was built (evicted, failed or
    /// closed).
    pub closed_total: u64,
    /// Acquisitions that exceeded `acquire_timeout`.
    pub timeouts_total: u64,
    /// Whether the pool has been closed.
    pub closed: bool,
}
