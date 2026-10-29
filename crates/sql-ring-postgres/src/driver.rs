//! The pool-facing driver.

use sql_ring_core::{Clock, Connector, Driver};

use crate::client::PgClient;
use crate::config::PgConfig;
use crate::error::PgError;

/// A [`Driver`] that opens PostgreSQL connections over any [`Connector`].
///
/// The connector decides how bytes reach the server – compio TCP, tokio-uring
/// TCP, an in-memory pipe in tests, or a future TLS wrapper – while this driver
/// owns the PostgreSQL handshake and the pool-facing lifecycle.
///
/// ```ignore
/// let driver = PgDriver::new(
///     PgConfig::builder().user("app").password("secret").build()?,
///     CompioConnector,
///     CompioClock,
/// );
/// let pool = Pool::new(driver, PoolConfig::builder().max_size(8).build()?);
/// ```
#[derive(Debug, Clone)]
pub struct PgDriver<C: Connector, K: Clock> {
    config: PgConfig,
    connector: C,
    clock: K,
}

impl<C: Connector, K: Clock> PgDriver<C, K> {
    /// Combine settings, a transport and a clock.
    pub fn new(config: PgConfig, connector: C, clock: K) -> Self {
        Self {
            config,
            connector,
            clock,
        }
    }

    /// The connection settings.
    pub fn config(&self) -> &PgConfig {
        &self.config
    }

    /// Open one connection without a pool.
    ///
    /// # Errors
    ///
    /// Returns a transport error when the connector fails and a driver error
    /// when the handshake fails.
    pub async fn open(&self) -> Result<PgClient<C::Io>, PgError> {
        let io = self
            .connector
            .connect(&self.config.address())
            .await
            .map_err(PgError::Io)?;
        PgClient::connect_with(io, self.config.clone()).await
    }
}

impl<C: Connector, K: Clock> Driver for PgDriver<C, K> {
    type Error = PgError;
    type Connection = PgClient<C::Io>;
    type Clock = K;

    fn clock(&self) -> &Self::Clock {
        &self.clock
    }

    async fn connect(&self) -> Result<Self::Connection, Self::Error> {
        self.open().await
    }
}
