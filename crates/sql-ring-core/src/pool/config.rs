//! Pool configuration and validation.

use std::fmt;
use std::time::Duration;

/// How an idle connection is chosen when several are available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReuseStrategy {
    /// Reuse the most recently returned connection first (hot sockets, best
    /// cache locality). This is the default.
    #[default]
    Lifo,
    /// Reuse the longest-idle connection first.
    Fifo,
}

/// Why a [`PoolConfig`] was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// `max_size` must be at least one.
    MaxSizeZero,
    /// `min_idle` cannot be greater than `max_size`.
    MinIdleExceedsMax {
        /// The configured minimum.
        min_idle: usize,
        /// The configured maximum.
        max_size: usize,
    },
    /// A timeout was set to zero, which would disable the feature it enables.
    ZeroDuration {
        /// Name of the offending setting.
        field: &'static str,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MaxSizeZero => f.write_str("pool max_size must be at least 1"),
            Self::MinIdleExceedsMax { min_idle, max_size } => write!(
                f,
                "pool min_idle ({min_idle}) must not exceed max_size ({max_size})"
            ),
            Self::ZeroDuration { field } => {
                write!(f, "pool setting `{field}` must be non-zero")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// Everything the pool needs to know about its own behaviour.
///
/// Build one with [`PoolConfig::builder`]; the builder validates combinations
/// that would otherwise fail at runtime.
#[derive(Debug, Clone)]
pub struct PoolConfig {
    pub(crate) max_size: usize,
    pub(crate) min_idle: usize,
    pub(crate) acquire_timeout: Option<Duration>,
    pub(crate) idle_timeout: Option<Duration>,
    pub(crate) max_lifetime: Option<Duration>,
    pub(crate) test_on_acquire: bool,
    pub(crate) reuse: ReuseStrategy,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            max_size: 10,
            min_idle: 0,
            acquire_timeout: Some(Duration::from_secs(30)),
            idle_timeout: Some(Duration::from_secs(10 * 60)),
            max_lifetime: Some(Duration::from_secs(30 * 60)),
            test_on_acquire: true,
            reuse: ReuseStrategy::Lifo,
        }
    }
}

impl PoolConfig {
    /// Start building a configuration.
    pub fn builder() -> PoolConfigBuilder {
        PoolConfigBuilder {
            config: Self::default(),
        }
    }

    /// Maximum number of live connections (idle plus checked out).
    pub fn max_size(&self) -> usize {
        self.max_size
    }

    /// Number of connections [`Pool::maintain`](crate::Pool::maintain) tries to
    /// keep idle.
    pub fn min_idle(&self) -> usize {
        self.min_idle
    }

    /// How long [`Pool::acquire`](crate::Pool::acquire) may wait, including
    /// connection creation.
    pub fn acquire_timeout(&self) -> Option<Duration> {
        self.acquire_timeout
    }

    /// How long a connection may sit idle before it is discarded.
    pub fn idle_timeout(&self) -> Option<Duration> {
        self.idle_timeout
    }

    /// How long a connection may live, in total, before it is discarded.
    pub fn max_lifetime(&self) -> Option<Duration> {
        self.max_lifetime
    }

    /// Whether an idle connection is pinged before being handed out.
    pub fn test_on_acquire(&self) -> bool {
        self.test_on_acquire
    }

    /// Which idle connection is reused first.
    pub fn reuse(&self) -> ReuseStrategy {
        self.reuse
    }
}

/// Builder for [`PoolConfig`].
#[derive(Debug, Clone)]
pub struct PoolConfigBuilder {
    config: PoolConfig,
}

impl PoolConfigBuilder {
    /// Set the maximum number of live connections. Defaults to 10.
    #[must_use]
    pub fn max_size(mut self, max_size: usize) -> Self {
        self.config.max_size = max_size;
        self
    }

    /// Try to keep this many connections idle. Defaults to 0.
    #[must_use]
    pub fn min_idle(mut self, min_idle: usize) -> Self {
        self.config.min_idle = min_idle;
        self
    }

    /// Bound the time an acquisition may take. Defaults to 30 seconds.
    #[must_use]
    pub fn acquire_timeout(mut self, timeout: Duration) -> Self {
        self.config.acquire_timeout = Some(timeout);
        self
    }

    /// Wait for a connection forever.
    #[must_use]
    pub fn without_acquire_timeout(mut self) -> Self {
        self.config.acquire_timeout = None;
        self
    }

    /// Discard connections that have been idle for longer than `timeout`.
    /// Defaults to 10 minutes.
    #[must_use]
    pub fn idle_timeout(mut self, timeout: Duration) -> Self {
        self.config.idle_timeout = Some(timeout);
        self
    }

    /// Never discard a connection for being idle.
    #[must_use]
    pub fn without_idle_timeout(mut self) -> Self {
        self.config.idle_timeout = None;
        self
    }

    /// Discard connections older than `lifetime`. Defaults to 30 minutes.
    #[must_use]
    pub fn max_lifetime(mut self, lifetime: Duration) -> Self {
        self.config.max_lifetime = Some(lifetime);
        self
    }

    /// Never discard a connection because of its age.
    #[must_use]
    pub fn without_max_lifetime(mut self) -> Self {
        self.config.max_lifetime = None;
        self
    }

    /// Ping a connection before handing it out. Defaults to `true`.
    ///
    /// Disable this when the database never drops idle sessions; it saves one
    /// round trip per acquisition.
    #[must_use]
    pub fn test_on_acquire(mut self, test: bool) -> Self {
        self.config.test_on_acquire = test;
        self
    }

    /// Choose which idle connection is reused first. Defaults to
    /// [`ReuseStrategy::Lifo`].
    #[must_use]
    pub fn reuse(mut self, strategy: ReuseStrategy) -> Self {
        self.config.reuse = strategy;
        self
    }

    /// Validate and produce the configuration.
    ///
    /// # Errors
    ///
    /// Returns [`ConfigError`] when `max_size` is zero, when `min_idle`
    /// exceeds `max_size`, or when a timeout is zero.
    pub fn build(self) -> Result<PoolConfig, ConfigError> {
        let config = self.config;
        if config.max_size == 0 {
            return Err(ConfigError::MaxSizeZero);
        }
        if config.min_idle > config.max_size {
            return Err(ConfigError::MinIdleExceedsMax {
                min_idle: config.min_idle,
                max_size: config.max_size,
            });
        }
        if config.acquire_timeout == Some(Duration::ZERO) {
            return Err(ConfigError::ZeroDuration {
                field: "acquire_timeout",
            });
        }
        if config.idle_timeout == Some(Duration::ZERO) {
            return Err(ConfigError::ZeroDuration {
                field: "idle_timeout",
            });
        }
        if config.max_lifetime == Some(Duration::ZERO) {
            return Err(ConfigError::ZeroDuration {
                field: "max_lifetime",
            });
        }
        Ok(config)
    }
}
