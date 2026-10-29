//! Pool policies without a database.
//!
//! A mock driver and a manual clock make every behaviour deterministic: nothing
//! sleeps, nothing connects, and time only moves when this program says so.
//!
//! ```text
//! cargo run -p sql-ring-testkit --example pool_policies
//! ```

use std::time::Duration;

use futures_executor::block_on;
use sql_ring_core::{Pool, PoolConfig};
use sql_ring_testkit::{ManualClock, MockDriver};

fn main() {
    let clock = ManualClock::new();
    let driver = MockDriver::new(clock.clone());
    let config = PoolConfig::builder()
        .max_size(2)
        .test_on_acquire(false)
        .idle_timeout(Duration::from_secs(60))
        .build()
        .expect("valid configuration");
    let pool = Pool::new(driver.clone(), config);

    block_on(async {
        // A connection that was used and returned.
        let mut connection = pool.acquire().await.expect("connection");
        connection.mark_dirty();
        drop(connection);
        println!("after release:        {:?}", pool.stats());
        println!("connections opened:   {}", driver.connects());

        // Reuse runs the deferred reset instead of reconnecting.
        let connection = pool.acquire().await.expect("reused connection");
        println!("resets performed:     {}", driver.resets());
        println!("connections opened:   {}", driver.connects());
        drop(connection);

        // Time passes: the idle connection is evicted and `min_idle` refilled.
        clock.advance(Duration::from_secs(61));
        pool.maintain().await.expect("maintenance");
        println!("after idle timeout:   {:?}", pool.stats());

        // Shutting the pool down drains the idle queue.
        pool.close();
        println!("after close:          {:?}", pool.stats());
    });
}
