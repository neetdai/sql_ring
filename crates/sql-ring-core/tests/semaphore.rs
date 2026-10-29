//! Behavioural tests for the fair semaphore.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_executor::LocalPool;
use futures_util::task::{LocalSpawnExt, noop_waker};
use sql_ring_core::{Acquire, Permit, Semaphore};

fn poll_once<F: std::future::Future + Unpin>(future: &mut F) -> Poll<F::Output> {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    std::pin::Pin::new(future).poll(&mut cx)
}

/// Poll an acquisition that cannot block (a permit is free).
fn acquire_now(sem: &Semaphore) -> Permit {
    let mut future = sem.acquire();
    match poll_once(&mut future) {
        Poll::Ready(Some(permit)) => permit,
        other => panic!("expected an uncontended permit, got {other:?}"),
    }
}

#[test]
fn hands_out_available_permits_and_queues_the_rest() {
    let sem = Semaphore::new(2);
    let first = acquire_now(&sem);
    let second = acquire_now(&sem);
    assert_eq!(sem.available(), 0);

    let mut third: Acquire = sem.acquire();
    assert!(poll_once(&mut third).is_pending());
    assert_eq!(sem.waiter_count(), 1);

    drop(first);
    // The waiting future now owns the permit; the counter stays at zero.
    assert_eq!(sem.available(), 0);
    match poll_once(&mut third) {
        Poll::Ready(Some(permit)) => drop(permit),
        other => panic!("expected a granted permit, got {other:?}"),
    }
    drop(second);
    assert_eq!(sem.available(), 2);
}

#[test]
fn cancellation_never_loses_a_permit() {
    let sem = Semaphore::new(1);
    let held = acquire_now(&sem);

    // Waiting, then dropped: the permit must go back to the counter.
    let mut waiter = sem.acquire();
    assert!(poll_once(&mut waiter).is_pending());
    drop(waiter);
    drop(held);
    assert_eq!(sem.available(), 1);
}

#[test]
fn cancellation_after_grant_returns_the_permit() {
    let sem = Semaphore::new(1);
    let held = acquire_now(&sem);

    let mut waiter = sem.acquire();
    assert!(poll_once(&mut waiter).is_pending());
    // Release grants the permit to the waiter...
    drop(held);
    // ...which is then dropped without observing it.
    drop(waiter);

    assert_eq!(sem.available(), 1);
    let again = acquire_now(&sem);
    drop(again);
    assert_eq!(sem.available(), 1);
}

#[test]
fn close_releases_every_waiter() {
    let sem = Semaphore::new(1);
    let held = acquire_now(&sem);
    let mut waiter = sem.acquire();
    assert!(poll_once(&mut waiter).is_pending());

    sem.close();
    assert!(sem.is_closed());
    match poll_once(&mut waiter) {
        Poll::Ready(None) => {}
        other => panic!("expected the acquisition to be cancelled, got {other:?}"),
    }
    assert!(sem.try_acquire().is_none());
    drop(held);
}

#[test]
fn waiters_are_served_in_fifo_order() {
    let sem = Semaphore::new(1);
    let held = acquire_now(&sem);
    let order = Rc::new(RefCell::new(Vec::new()));
    let mut local = LocalPool::new();

    for index in 0..3u32 {
        let sem = sem.clone();
        let order = Rc::clone(&order);
        local
            .spawner()
            .spawn_local(async move {
                let permit = sem.acquire().await.expect("semaphore stays open");
                order.borrow_mut().push(index);
                drop(permit);
            })
            .expect("local pool accepts the task");
    }
    local.run_until_stalled();
    assert!(order.borrow().is_empty());
    assert_eq!(sem.waiter_count(), 3);

    drop(held);
    local.run_until_stalled();
    assert_eq!(*order.borrow(), vec![0, 1, 2]);
    assert_eq!(sem.available(), 1);
    assert_eq!(sem.waiter_count(), 0);
}

#[test]
fn try_acquire_does_not_overtake_waiters() {
    let sem = Semaphore::new(1);
    let held = acquire_now(&sem);
    let mut waiter = sem.acquire();
    assert!(poll_once(&mut waiter).is_pending());

    // Even after a release, the queued waiter owns the permit.
    drop(held);
    assert!(sem.try_acquire().is_none());
    match poll_once(&mut waiter) {
        Poll::Ready(Some(permit)) => drop(permit),
        other => panic!("expected a granted permit, got {other:?}"),
    }
    // Dropping the permit returns it to the semaphore.
    assert_eq!(sem.available(), 1);
}

#[test]
fn semaphore_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Semaphore>();
    assert_send_sync::<Arc<Semaphore>>();
}
