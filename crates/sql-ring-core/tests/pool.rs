//! Deterministic pool behaviour tests.
//!
//! Every test uses [`ManualClock`] and [`MockDriver`]: no sleeping, no network,
//! no database. Time only moves when a test calls `clock.advance`.

use std::cell::RefCell;
use std::rc::Rc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_executor::LocalPool;
use futures_util::task::{LocalSpawnExt, noop_waker};
use sql_ring_core::{Pool, PoolConfig, PoolConfigBuilder, PoolError};
use sql_ring_testkit::{ManualClock, MockDriver, MockError, block_on};

fn config() -> PoolConfigBuilder {
    PoolConfig::builder().max_size(4).test_on_acquire(false)
}

fn setup(builder: PoolConfigBuilder) -> (Pool<MockDriver>, ManualClock, MockDriver) {
    let clock = ManualClock::new();
    let driver = MockDriver::new(clock.clone());
    let pool = Pool::new(driver.clone(), builder.build().expect("valid config"));
    (pool, clock, driver)
}

fn poll_once<F: std::future::Future + Unpin>(future: &mut F) -> Poll<F::Output> {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    std::pin::Pin::new(future).poll(&mut cx)
}

#[test]
fn reuses_idle_connections() {
    let (pool, _clock, driver) = setup(config());

    let first = block_on(pool.acquire()).expect("first connection");
    let first_id = first.id();
    assert_eq!(driver.connects(), 1);
    drop(first);

    let second = block_on(pool.acquire()).expect("reused connection");
    assert_eq!(second.id(), first_id);
    assert_eq!(driver.connects(), 1);
    drop(second);

    let stats = pool.stats();
    assert_eq!((stats.idle, stats.in_use, stats.size), (1, 0, 1));
    assert_eq!(stats.created_total, 1);
}

#[test]
fn fifo_reuse_picks_the_longest_idle_connection() {
    let (pool, _clock, _driver) = setup(
        config()
            .max_size(2)
            .reuse(sql_ring_core::ReuseStrategy::Fifo),
    );
    let a = block_on(pool.acquire()).unwrap();
    let b = block_on(pool.acquire()).unwrap();
    let (a_id, b_id) = (a.id(), b.id());
    assert_ne!(a_id, b_id);
    drop(a);
    drop(b);

    // FIFO returns `a` first, LIFO would return `b`.
    let next = block_on(pool.acquire()).unwrap();
    assert_eq!(next.id(), a_id);
}

#[test]
fn respects_max_size_and_times_out() {
    let (pool, clock, _driver) =
        setup(config().max_size(1).acquire_timeout(Duration::from_secs(5)));
    let held = block_on(pool.acquire()).unwrap();

    let outcome: Rc<RefCell<Option<Result<(), String>>>> = Rc::new(RefCell::new(None));
    let mut local = LocalPool::new();
    {
        let pool = pool.clone();
        let outcome = Rc::clone(&outcome);
        local
            .spawner()
            .spawn_local(async move {
                let result = pool.acquire().await.map(|_| ()).map_err(|e| e.to_string());
                *outcome.borrow_mut() = Some(result);
            })
            .unwrap();
    }
    local.run_until_stalled();
    assert!(outcome.borrow().is_none(), "acquire must wait");
    assert_eq!(pool.stats().in_use, 1);
    assert_eq!(pool.stats().waiters, 1);

    clock.advance(Duration::from_secs(6));
    local.run_until_stalled();

    let error = outcome
        .borrow_mut()
        .take()
        .expect("task finished")
        .unwrap_err();
    assert!(error.contains("timed out"), "unexpected error: {error}");
    assert_eq!(pool.stats().timeouts_total, 1);
    drop(held);
}

#[test]
fn waiters_are_served_in_fifo_order() {
    let (pool, _clock, driver) = setup(config().max_size(1));
    let held = block_on(pool.acquire()).unwrap();
    let order = Rc::new(RefCell::new(Vec::new()));
    let mut local = LocalPool::new();

    for index in 0..3usize {
        let pool = pool.clone();
        let order = Rc::clone(&order);
        local
            .spawner()
            .spawn_local(async move {
                let conn = pool.acquire().await.expect("pool stays open");
                order.borrow_mut().push((index, conn.id()));
            })
            .unwrap();
    }
    local.run_until_stalled();
    assert!(order.borrow().is_empty());

    drop(held);
    local.run_until_stalled();

    assert_eq!(*order.borrow(), vec![(0, 0), (1, 0), (2, 0)]);
    assert_eq!(driver.connects(), 1, "waiters reuse the same connection");
}

#[test]
fn idle_timeout_discards_connections() {
    let (pool, clock, driver) = setup(config().max_size(2).idle_timeout(Duration::from_secs(60)));
    {
        let conn = block_on(pool.acquire()).unwrap();
        assert_eq!(conn.id(), 0);
    }
    clock.advance(Duration::from_secs(61));

    let conn = block_on(pool.acquire()).unwrap();
    assert_eq!(conn.id(), 1);
    assert_eq!(driver.connects(), 2);
    assert_eq!(pool.stats().closed_total, 1);
}

#[test]
fn max_lifetime_discards_connections_that_are_still_warm() {
    let (pool, clock, driver) = setup(
        config()
            .max_size(2)
            .max_lifetime(Duration::from_secs(100))
            .idle_timeout(Duration::from_secs(3600)),
    );
    {
        let conn = block_on(pool.acquire()).unwrap();
        assert_eq!(conn.id(), 0);
    }
    clock.advance(Duration::from_secs(101));

    let conn = block_on(pool.acquire()).unwrap();
    assert_eq!(conn.id(), 1);
    assert_eq!(driver.connects(), 2);
}

#[test]
fn failing_ping_discards_the_connection() {
    let (pool, _clock, driver) = setup(config().test_on_acquire(true));
    {
        let conn = block_on(pool.acquire()).unwrap();
        assert_eq!(conn.id(), 0);
    }
    driver.fail_next_pings(1);

    let conn = block_on(pool.acquire()).unwrap();
    assert_eq!(conn.id(), 1, "the failed connection must not be reused");
    assert_eq!(driver.pings(), 1);
    assert_eq!(driver.connects(), 2);
}

#[test]
fn broken_transport_is_discarded_on_release() {
    let (pool, _clock, driver) = setup(config());
    {
        let conn = block_on(pool.acquire()).unwrap();
        conn.break_transport();
    }
    assert_eq!(pool.stats().idle, 0, "broken connections never idle");

    let conn = block_on(pool.acquire()).unwrap();
    assert_eq!(conn.id(), 1);
    assert_eq!(driver.connects(), 2);
}

#[test]
fn dirty_connections_are_reset_before_reuse() {
    let (pool, _clock, driver) = setup(config());
    {
        let mut conn = block_on(pool.acquire()).unwrap();
        conn.mark_dirty();
    }
    assert_eq!(pool.stats().idle, 1, "the connection is kept for reuse");

    let conn = block_on(pool.acquire()).unwrap();
    assert_eq!(conn.id(), 0);
    assert_eq!(driver.resets(), 1);
    assert_eq!(driver.connects(), 1);
}

#[test]
fn failed_reset_discards_the_connection() {
    let (pool, _clock, driver) = setup(config());
    driver.fail_next_resets(1);
    {
        let mut conn = block_on(pool.acquire()).unwrap();
        conn.mark_dirty();
    }

    let conn = block_on(pool.acquire()).unwrap();
    assert_eq!(conn.id(), 1);
    assert_eq!(driver.resets(), 1);
    assert_eq!(driver.connects(), 2);
}

#[test]
fn connect_failures_are_reported_and_do_not_leak_slots() {
    let (pool, _clock, driver) = setup(config());
    driver.fail_next_connects(1);

    let error = block_on(pool.acquire()).unwrap_err();
    assert!(matches!(error, PoolError::Connect(MockError::Connect)));
    assert_eq!(pool.stats().in_use, 0);

    // The permit was released: the next acquisition succeeds. A failed attempt
    // creates no connection, so it does not consume a connection id either.
    let conn = block_on(pool.acquire()).expect("pool recovers");
    assert_eq!(conn.id(), 0);
}

#[test]
fn closing_the_pool_drains_idle_connections_and_rejects_acquires() {
    let (pool, _clock, _driver) = setup(config());
    {
        let _conn = block_on(pool.acquire()).unwrap();
    }
    pool.close();
    pool.close(); // idempotent
    assert!(pool.is_closed());
    assert_eq!(pool.stats().idle, 0);
    assert_eq!(pool.stats().closed_total, 1);

    let error = block_on(pool.acquire()).unwrap_err();
    assert!(error.is_closed());
}

#[test]
fn closing_the_pool_wakes_waiters() {
    let (pool, _clock, _driver) = setup(config().max_size(1));
    let held = block_on(pool.acquire()).unwrap();
    let outcome: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let mut local = LocalPool::new();
    {
        let pool = pool.clone();
        let outcome = Rc::clone(&outcome);
        local
            .spawner()
            .spawn_local(async move {
                let result = pool.acquire().await.map(|_| ()).map_err(|e| e.to_string());
                *outcome.borrow_mut() = Some(result.unwrap_err_or_ok());
            })
            .unwrap();
    }
    local.run_until_stalled();
    assert!(outcome.borrow().is_none());

    pool.close();
    local.run_until_stalled();
    let message = outcome.borrow_mut().take().expect("waiter finished");
    assert!(message.contains("closed"), "unexpected message: {message}");
    drop(held);
}

#[test]
fn min_idle_is_topped_up_by_maintain() {
    let (pool, _clock, driver) = setup(config().max_size(4).min_idle(2));
    block_on(pool.maintain()).expect("maintenance succeeds");
    assert_eq!(driver.connects(), 2);
    assert_eq!(pool.stats().idle, 2);

    block_on(pool.maintain()).expect("maintenance is idempotent");
    assert_eq!(driver.connects(), 2);
}

#[test]
fn try_acquire_only_returns_ready_connections() {
    let (pool, _clock, _driver) = setup(config());
    assert!(pool.try_acquire().is_none(), "nothing idle yet");

    {
        let conn = block_on(pool.acquire()).unwrap();
        assert_eq!(conn.id(), 0);
    }
    let conn = pool.try_acquire().expect("idle connection is ready");
    assert_eq!(conn.id(), 0);
}

#[test]
fn cancelled_acquire_does_not_leak_a_slot() {
    let (pool, _clock, _driver) = setup(config().max_size(1));
    let held = block_on(pool.acquire()).unwrap();

    // `Box::pin` owns the future, so dropping it really cancels the
    // acquisition (`pin!` would only borrow it and leave it waiting).
    let mut waiter = Box::pin(pool.acquire());
    assert!(poll_once(&mut waiter).is_pending());
    drop(waiter);

    drop(held);
    let conn = block_on(pool.acquire()).expect("slot was released");
    assert_eq!(conn.id(), 0);
    assert_eq!(pool.stats().size, 1);
}

#[test]
fn stats_track_idle_and_in_use_connections() {
    let (pool, _clock, _driver) = setup(config());
    let a = block_on(pool.acquire()).unwrap();
    let b = block_on(pool.acquire()).unwrap();

    let stats = pool.stats();
    assert_eq!((stats.in_use, stats.idle, stats.size), (2, 0, 2));

    drop(a);
    let stats = pool.stats();
    assert_eq!((stats.in_use, stats.idle, stats.size), (1, 1, 2));

    drop(b);
    let stats = pool.stats();
    assert_eq!((stats.in_use, stats.idle, stats.size), (0, 2, 2));
    assert_eq!(stats.max_size, 4);
}

#[test]
fn with_borrows_a_connection_for_the_closure() {
    let (pool, _clock, _driver) = setup(config());
    let id = block_on(pool.with(async |conn| Ok::<_, MockError>(conn.id()))).expect("closure runs");
    assert_eq!(id, 0);
}

trait UnwrapErrOrOk {
    fn unwrap_err_or_ok(self) -> String;
}

impl UnwrapErrOrOk for Result<(), String> {
    fn unwrap_err_or_ok(self) -> String {
        match self {
            Ok(()) => "acquired".to_owned(),
            Err(error) => error,
        }
    }
}
