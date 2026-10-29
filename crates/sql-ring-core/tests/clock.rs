//! Deterministic clock behaviour used by every timeout in the pool.

use std::future::Future;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_util::task::noop_waker;
use sql_ring_core::Clock;
use sql_ring_testkit::ManualClock;

fn poll_once<F: Future>(mut future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    future.as_mut().poll(&mut cx)
}

#[test]
fn time_only_moves_when_advanced() {
    let clock = ManualClock::new();
    let start = clock.now();
    assert_eq!(clock.now(), start);

    clock.advance(Duration::from_millis(250));
    assert_eq!(clock.now(), start + Duration::from_millis(250));
}

#[test]
fn sleep_completes_when_time_reaches_the_deadline() {
    let clock = ManualClock::new();
    let mut sleep = Box::pin(clock.sleep(Duration::from_secs(10)));

    assert!(poll_once(sleep.as_mut()).is_pending());
    clock.advance(Duration::from_secs(9));
    assert!(poll_once(sleep.as_mut()).is_pending());
    assert_eq!(clock.pending_sleeps(), 1);

    clock.advance(Duration::from_secs(1));
    assert_eq!(poll_once(sleep.as_mut()), Poll::Ready(()));
    assert_eq!(clock.pending_sleeps(), 0);
}

#[test]
fn dropping_a_sleep_unregisters_its_timer() {
    let clock = ManualClock::new();
    {
        let mut sleep = Box::pin(clock.sleep(Duration::from_secs(5)));
        assert!(poll_once(sleep.as_mut()).is_pending());
        assert_eq!(clock.pending_sleeps(), 1);
    }
    assert_eq!(clock.pending_sleeps(), 0, "cancelled timers are removed");
}

#[test]
fn advancing_wakes_all_due_timers_at_once() {
    let clock = ManualClock::new();
    let mut short = Box::pin(clock.sleep(Duration::from_secs(1)));
    let mut long = Box::pin(clock.sleep(Duration::from_secs(5)));
    assert!(poll_once(short.as_mut()).is_pending());
    assert!(poll_once(long.as_mut()).is_pending());

    clock.advance(Duration::from_secs(3));
    assert_eq!(poll_once(short.as_mut()), Poll::Ready(()));
    assert!(poll_once(long.as_mut()).is_pending());

    clock.advance(Duration::from_secs(2));
    assert_eq!(poll_once(long.as_mut()), Poll::Ready(()));
    assert_eq!(clock.pending_sleeps(), 0);
}

#[test]
fn clocks_are_shared_by_clone() {
    let clock = ManualClock::new();
    let other = clock.clone();
    other.advance(Duration::from_secs(1));
    assert_eq!(clock.now(), other.now());
}
