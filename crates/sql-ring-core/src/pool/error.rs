//! Pool errors.

use std::error::Error;
use std::fmt;

use crate::pool::ConfigError;

/// Anything that can go wrong while acquiring a connection.
#[derive(Debug)]
pub enum PoolError<E> {
    /// The pool was closed, either while waiting or before the call.
    Closed,
    /// `acquire_timeout` elapsed before a connection became available.
    TimedOut,
    /// Creating a new connection failed.
    Connect(E),
    /// The configuration was rejected.
    Config(ConfigError),
}

impl<E: fmt::Display> fmt::Display for PoolError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Closed => f.write_str("connection pool is closed"),
            Self::TimedOut => f.write_str("timed out waiting for a pooled connection"),
            Self::Connect(error) => write!(f, "failed to create a connection: {error}"),
            Self::Config(error) => write!(f, "invalid pool configuration: {error}"),
        }
    }
}

impl<E: Error + 'static> Error for PoolError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Connect(error) => Some(error),
            Self::Config(error) => Some(error),
            Self::Closed | Self::TimedOut => None,
        }
    }
}

impl<E> PoolError<E> {
    /// Whether the failure is a closed pool rather than a database error.
    pub fn is_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    /// Whether the failure was an acquisition timeout.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Self::TimedOut)
    }
}

/// Result of [`Pool::with`](crate::Pool::with): the closure's own error is kept
/// distinct from pool-level failures.
#[derive(Debug)]
pub enum PooledError<P, E> {
    /// Acquiring the connection failed.
    Pool(PoolError<P>),
    /// The closure returned an error.
    Operation(E),
}

impl<P, E> From<PoolError<P>> for PooledError<P, E> {
    fn from(error: PoolError<P>) -> Self {
        Self::Pool(error)
    }
}

impl<P: fmt::Display, E: fmt::Display> fmt::Display for PooledError<P, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pool(error) => error.fmt(f),
            Self::Operation(error) => error.fmt(f),
        }
    }
}

impl<P: Error + 'static, E: Error + 'static> Error for PooledError<P, E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Pool(error) => Some(error),
            Self::Operation(error) => Some(error),
        }
    }
}
