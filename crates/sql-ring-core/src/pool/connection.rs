//! The RAII guard returned by [`Pool::acquire`](crate::Pool::acquire).

use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::Instant;

use crate::pool::{Idle, PoolInner};
use crate::sync::Permit;
use crate::{Clock, Connection, Driver, lock};

/// A connection checked out of a [`Pool`](crate::Pool).
///
/// Dereferences to the driver's connection type, so driver methods are called
/// directly on the guard:
///
/// ```ignore
/// let mut conn = pool.acquire().await?;
/// let rows = conn.query("SELECT 1", &[]).await?;
/// ```
///
/// Dropping the guard returns the connection to the pool. Release is
/// synchronous and never blocks: the pool records that the connection needs a
/// [`reset`](crate::Connection::reset) and performs it on the next acquisition.
pub struct PoolConnection<D: Driver> {
    inner: Arc<PoolInner<D>>,
    conn: Option<D::Connection>,
    permit: Option<Permit>,
    created_at: Instant,
    dirty: bool,
    closed: bool,
}

impl<D: Driver> PoolConnection<D> {
    pub(crate) fn new(
        inner: Arc<PoolInner<D>>,
        conn: D::Connection,
        created_at: Instant,
        permit: Permit,
        dirty: bool,
    ) -> Self {
        Self {
            inner,
            conn: Some(conn),
            permit: Some(permit),
            created_at,
            dirty,
            closed: false,
        }
    }

    /// Mark the session as dirty before returning it.
    ///
    /// Call this after an error that may have left the session in a non-idle
    /// state (for example a failed statement in an explicit transaction). The
    /// pool will run [`Connection::reset`](crate::Connection::reset) before
    /// reusing the connection.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Whether the guard is marked dirty.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Close the connection gracefully instead of returning it to the pool.
    ///
    /// This is the only way to run an asynchronous close (for PostgreSQL, the
    /// `Terminate` message); a plain `drop` closes the socket without a
    /// protocol goodbye.
    ///
    /// # Errors
    ///
    /// Propagates the driver's error from [`Connection::close`].
    pub async fn close(mut self) -> Result<(), D::Error> {
        self.closed = true;
        let conn = self
            .conn
            .take()
            .expect("pooled connection was already closed");
        self.inner.note_released();
        self.inner.note_closed(1);
        // `self` is dropped after this await; with `conn == None` the drop only
        // releases the permit.
        conn.close().await
    }
}

impl<D: Driver> Deref for PoolConnection<D> {
    type Target = D::Connection;

    fn deref(&self) -> &Self::Target {
        self.conn
            .as_ref()
            .expect("pooled connection used after close")
    }
}

impl<D: Driver> DerefMut for PoolConnection<D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.conn
            .as_mut()
            .expect("pooled connection used after close")
    }
}

impl<D: Driver> std::fmt::Debug for PoolConnection<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PoolConnection")
            .field("dirty", &self.dirty)
            .finish_non_exhaustive()
    }
}

impl<D: Driver> Drop for PoolConnection<D> {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            // Closed through `PoolConnection::close`; counters are settled.
            return;
        };
        let permit = self.permit.take();
        let now = self.inner.driver.clock().now();
        let reusable = !self.closed && conn.is_usable();
        let needs_reset = self.dirty || conn.needs_reset();

        let mut slot = Some(conn);
        let reused = if reusable {
            let mut state = lock(&self.inner.state);
            if state.closed {
                false
            } else {
                let conn = slot.take().expect("connection is present");
                state.idle.push_back(Idle {
                    conn,
                    created_at: self.created_at,
                    idle_since: now,
                    needs_reset,
                });
                true
            }
        } else {
            false
        };

        self.inner.note_released();
        if !reused {
            self.inner.note_closed(1);
            drop(slot);
        }
        // Release the permit after the connection is back in the idle queue, so
        // a waiter that wakes up is guaranteed to find it there.
        drop(permit);
    }
}
