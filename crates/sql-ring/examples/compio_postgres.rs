//! A pooled PostgreSQL client running on compio.
//!
//! Needs a live server:
//!
//! ```text
//! PGHOST=localhost PGPORT=5432 PGUSER=postgres PGPASSWORD=secret PGDATABASE=postgres \
//!   cargo run -p sql-ring --features postgres --example compio_postgres
//! ```

use std::env;
use std::error::Error;
use std::time::Duration;

use sql_ring::pg::{PgConfig, PgDriver};
use sql_ring::{CompioClock, CompioConnector, Pool, PoolConfig};

fn var(name: &str, default: &str) -> String {
    env::var(name).unwrap_or_else(|_| default.to_owned())
}

fn main() -> Result<(), Box<dyn Error>> {
    let port: u16 = var("PGPORT", "5432").parse()?;
    let mut builder = PgConfig::builder()
        .host(var("PGHOST", "localhost"))
        .port(port)
        .user(var("PGUSER", "postgres"))
        .database(var("PGDATABASE", "postgres"));
    if let Ok(password) = env::var("PGPASSWORD") {
        builder = builder.password(password);
    }
    let config = builder.build()?;

    let runtime = compio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        let driver = PgDriver::new(config, CompioConnector, CompioClock);
        let pool = Pool::new(
            driver,
            PoolConfig::builder()
                .max_size(4)
                .min_idle(1)
                .acquire_timeout(Duration::from_secs(5))
                .build()?,
        );

        // Warm the pool once; then `acquire` only pays for a reuse.
        pool.maintain().await?;

        let result = pool
            .with(async |client| {
                client
                    .query("SELECT $1::int4 + $2::int4 AS sum", &[&20i32, &22i32])
                    .await
            })
            .await?;
        let sum: i32 = result.rows()[0].get(0)?;
        println!("sum = {sum}");
        println!("pool = {:?}", pool.stats());

        pool.close();
        Ok::<(), Box<dyn Error>>(())
    })
}
