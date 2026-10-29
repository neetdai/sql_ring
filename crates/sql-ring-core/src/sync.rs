//! A small fair async semaphore used to bound a pool.
//!
//! Why not reuse an existing semaphore? The pool needs three things at once:
//! strict FIFO fairness (so a busy caller cannot starve a waiter), cancellation
//! safety (acquisition futures are frequently dropped, because
//! `acquire_timeout` and `select!` cancel them), and the ability to *close* the
//! semaphore so every waiter is released when the pool shuts down. Keeping
//! those semantics in one small, tested type is simpler than composing them
//! from primitives.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

/// The waiter has not been granted a permit yet.
const WAITING: u8 = 0;
/// A permit was handed to this waiter by [`Semaphore::release`].
const GRANTED: u8 = 1;
/// The waiter's future was dropped before it could take the permit.
const CANCELLED: u8 = 2;

/// Lock a mutex, recovering from poisoning.
///
/// A panic while a pool lock is held must not make the pool permanently
/// unusable: all state behind these locks is plain data, so the poisoning
/// report is ignored rather than propagated.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug)]
struct Waiter {
    state: AtomicU8,
    waker: Mutex<Option<Waker>>,
}

struct Inner {
    state: Mutex<State>,
}

struct State {
    permits: usize,
    waiters: VecDeque<Arc<Waiter>>,
    closed: bool,
}

/// A fair (FIFO) counting semaphore that can be closed.
///
/// Cloning is cheap: every clone refers to the same semaphore.
#[derive(Clone, Debug)]
pub struct Semaphore {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = lock(&self.state);
        f.debug_struct("Semaphore")
            .field("permits", &state.permits)
            .field("waiters", &state.waiters.len())
            .field("closed", &state.closed)
            .finish()
    }
}

impl Semaphore {
    /// Create a semaphore with `permits` permits available.
    pub fn new(permits: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    permits,
                    waiters: VecDeque::new(),
                    closed: false,
                }),
            }),
        }
    }

    /// Permits that are currently available.
    pub fn available(&self) -> usize {
        lock(&self.inner.state).permits
    }

    /// Number of tasks currently waiting for a permit.
    pub fn waiter_count(&self) -> usize {
        lock(&self.inner.state).waiters.len()
    }

    /// Whether [`Semaphore::close`] has been called.
    pub fn is_closed(&self) -> bool {
        lock(&self.inner.state).closed
    }

    /// Take a permit without waiting.
    ///
    /// Returns `None` if no permit is available, if another task is already
    /// waiting (fairness: latecomers never overtake waiters), or if the
    /// semaphore is closed.
    pub fn try_acquire(&self) -> Option<Permit> {
        let mut state = lock(&self.inner.state);
        if state.closed || state.permits == 0 || !state.waiters.is_empty() {
            return None;
        }
        state.permits -= 1;
        Some(Permit { sem: self.clone() })
    }

    /// Wait for a permit.
    ///
    /// The returned future is FIFO fair and cancellation safe: dropping it
    /// before completion never loses a permit. `None` means the semaphore was
    /// closed while waiting.
    pub fn acquire(&self) -> Acquire {
        Acquire {
            sem: self.clone(),
            waiter: None,
            completed: false,
            registered: false,
        }
    }

    /// Close the semaphore: every current and future waiter finishes with
    /// `None`, and permits are no longer handed out.
    pub fn close(&self) {
        let waiters = {
            let mut state = lock(&self.inner.state);
            if state.closed {
                return;
            }
            state.closed = true;
            std::mem::take(&mut state.waiters)
        };
        for waiter in waiters {
            waiter.state.store(CANCELLED, Ordering::Release);
            if let Some(waker) = lock(&waiter.waker).take() {
                waker.wake();
            }
        }
    }

    /// Give a permit back, waking the oldest waiter (or restoring the count).
    fn release(&self) {
        let granted = {
            let mut state = lock(&self.inner.state);
            if state.closed {
                return;
            }
            loop {
                match state.waiters.pop_front() {
                    None => {
                        state.permits += 1;
                        break None;
                    }
                    Some(waiter) => {
                        if waiter
                            .state
                            .compare_exchange(WAITING, GRANTED, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            break Some(waiter);
                        }
                        // Cancelled waiter: skip it and keep looking.
                    }
                }
            }
        };
        if let Some(waiter) = granted {
            if let Some(waker) = lock(&waiter.waker).take() {
                waker.wake();
            }
        }
    }
}

/// An owned permit. Dropping it returns the permit to the semaphore.
#[derive(Debug)]
pub struct Permit {
    sem: Semaphore,
}

impl Drop for Permit {
    fn drop(&mut self) {
        self.sem.release();
    }
}

/// The future returned by [`Semaphore::acquire`].
#[derive(Debug)]
pub struct Acquire {
    sem: Semaphore,
    waiter: Option<Arc<Waiter>>,
    completed: bool,
    registered: bool,
}

impl Future for Acquire {
    type Output = Option<Permit>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        assert!(
            !this.completed,
            "semaphore acquisition future polled after completion"
        );

        // A closed semaphore cancels every acquisition, on the first poll and
        // on every later poll (a waiter may be woken by `close`).
        if lock(&this.sem.inner.state).closed {
            this.completed = true;
            this.waiter = None;
            return Poll::Ready(None);
        }

        if !this.registered {
            let mut state = lock(&this.sem.inner.state);
            if state.closed {
                this.completed = true;
                return Poll::Ready(None);
            }
            // Fast path only when nobody is queued, so FIFO order is strict.
            if state.permits > 0 && state.waiters.is_empty() {
                state.permits -= 1;
                drop(state);
                this.completed = true;
                return Poll::Ready(Some(Permit {
                    sem: this.sem.clone(),
                }));
            }
            let waiter = Arc::new(Waiter {
                state: AtomicU8::new(WAITING),
                waker: Mutex::new(Some(cx.waker().clone())),
            });
            state.waiters.push_back(Arc::clone(&waiter));
            drop(state);
            this.waiter = Some(waiter);
            this.registered = true;
            return Poll::Pending;
        }

        let waiter = this
            .waiter
            .as_ref()
            .expect("registered implies a waiter")
            .clone();
        if waiter.state.load(Ordering::Acquire) == GRANTED {
            lock(&waiter.waker).take();
            this.waiter = None;
            this.completed = true;
            return Poll::Ready(Some(Permit {
                sem: this.sem.clone(),
            }));
        }

        // Refresh the waker, then re-check: `release` may have run between the
        // load above and this point.
        *lock(&waiter.waker) = Some(cx.waker().clone());
        if waiter.state.load(Ordering::Acquire) == GRANTED {
            lock(&waiter.waker).take();
            this.waiter = None;
            this.completed = true;
            return Poll::Ready(Some(Permit {
                sem: this.sem.clone(),
            }));
        }

        Poll::Pending
    }
}

impl Drop for Acquire {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let Some(waiter) = self.waiter.take() else {
            return;
        };
        if waiter
            .state
            .compare_exchange(WAITING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            // The tombstone stays in the queue until a release skips it.
            return;
        }
        // The permit had already been granted but was never observed, so give
        // it back instead of leaking it.
        self.sem.release();
    }
}
