//! End-to-end test: a real `compio` TCP socket, the real PostgreSQL driver, a
//! real pool.
//!
//! The server is scripted (it speaks just enough protocol v3), but everything
//! between it and the pool is production code: the compio adapter, the
//! `Buffered` framing, the driver state machine and the pool's reuse/discard
//! logic.

mod support;

use compio::net::TcpListener;
use futures_util::future::join;
use sql_ring_compio::{CompioClock, CompioConnector, CompioIo};
use sql_ring_core::{Connection, Pool, PoolConfig};
use sql_ring_postgres::{PgConfig, PgDriver};
use support::{FakeServer, serve_select_one};

#[compio::test]
async fn pool_reuses_connections_and_reconnects_after_a_drop() {
    let listener = TcpListener::bind("127.0.0.1:0".to_owned())
        .await
        .expect("bind loopback");
    let address = listener.local_addr().expect("local address");

    let server = async move {
        // First connection: authenticate, answer one query, then vanish.
        let (stream, _) = listener.accept().await.expect("first accept");
        let mut server = FakeServer::new(CompioIo::new(stream));
        server.read_startup().await;
        server.finish_trusted_startup().await;
        serve_select_one(&mut server).await;
        drop(server);

        // Second connection: the pool must reconnect transparently.
        let (stream, _) = listener.accept().await.expect("second accept");
        let mut server = FakeServer::new(CompioIo::new(stream));
        server.read_startup().await;
        server.finish_trusted_startup().await;
        serve_select_one(&mut server).await;
    };

    let client = async move {
        let config = PgConfig::builder()
            .host(address.ip().to_string())
            .port(address.port())
            .user("app")
            .password("unused")
            .build()
            .expect("valid configuration");
        let driver = PgDriver::new(config, CompioConnector, CompioClock);
        let pool = Pool::new(
            driver,
            PoolConfig::builder()
                .max_size(1)
                .test_on_acquire(false)
                .build()
                .expect("valid configuration"),
        );

        // 1) The first acquisition opens the connection and runs a query.
        let mut connection = pool.acquire().await.expect("first connection");
        let result = connection
            .query("SELECT 1", &[])
            .await
            .expect("first query");
        assert_eq!(result.rows()[0].get::<i32>(0).expect("int4 decodes"), 1);
        assert_eq!(pool.stats().created_total, 1);
        drop(connection);

        // 2) The idle connection is reused (no new startup) but the server has
        //    closed its side, so the query fails and poisons the connection.
        let mut connection = pool.acquire().await.expect("reused connection");
        assert_eq!(
            pool.stats().created_total,
            1,
            "the idle connection must be reused"
        );
        let error = connection
            .query("SELECT 1", &[])
            .await
            .expect_err("the server is gone");
        assert!(error.is_fatal(), "unexpected error: {error}");
        assert!(!connection.is_usable());
        drop(connection);

        // 3) The broken connection was discarded; the next acquisition
        //    reconnects and succeeds.
        let mut connection = pool.acquire().await.expect("reconnected");
        assert_eq!(pool.stats().created_total, 2);
        let result = connection
            .query("SELECT 1", &[])
            .await
            .expect("query after reconnect");
        assert_eq!(result.rows()[0].get::<i32>(0).expect("int4 decodes"), 1);
        drop(connection);

        let stats = pool.stats();
        assert_eq!(stats.in_use, 0);
        assert_eq!(stats.idle, 1);
        assert_eq!(stats.closed_total, 1);

        pool.close();
        assert!(pool.is_closed());
        assert_eq!(pool.stats().idle, 0);
    };

    let ((), ()) = join(server, client).await;
}
