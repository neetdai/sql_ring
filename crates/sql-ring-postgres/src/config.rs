//! Connection settings.

use std::fmt;

/// Why a [`PgConfig`] was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgConfigError {
    /// `host` was empty.
    EmptyHost,
    /// `user` was empty.
    EmptyUser,
    /// `port` was zero.
    InvalidPort,
}

impl fmt::Display for PgConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyHost => f.write_str("postgres host must not be empty"),
            Self::EmptyUser => f.write_str("postgres user must not be empty"),
            Self::InvalidPort => f.write_str("postgres port must be between 1 and 65535"),
        }
    }
}

impl std::error::Error for PgConfigError {}

/// How to connect to one PostgreSQL server.
///
/// Built with [`PgConfig::builder`]; defaults are `localhost:5432`,
/// `application_name = "sql-ring"` and no database (the server uses the user
/// name, as `psql` does).
#[derive(Clone, PartialEq, Eq)]
pub struct PgConfig {
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    database: Option<String>,
    application_name: String,
    options: Option<String>,
}

impl fmt::Debug for PgConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PgConfig")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("user", &self.user)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("database", &self.database)
            .field("application_name", &self.application_name)
            .field("options", &self.options)
            .finish()
    }
}

impl PgConfig {
    /// Start building a configuration.
    pub fn builder() -> PgConfigBuilder {
        PgConfigBuilder {
            config: Self {
                host: "localhost".to_owned(),
                port: 5432,
                user: String::new(),
                password: None,
                database: None,
                application_name: "sql-ring".to_owned(),
                options: None,
            },
        }
    }

    /// Server host name or IP address.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Server port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// User to authenticate as.
    pub fn user(&self) -> &str {
        &self.user
    }

    /// Password, if one is configured.
    pub fn password(&self) -> Option<&str> {
        self.password.as_deref()
    }

    /// Database to connect to (the server defaults to the user name).
    pub fn database(&self) -> Option<&str> {
        self.database.as_deref()
    }

    /// `application_name` reported to the server.
    pub fn application_name(&self) -> &str {
        &self.application_name
    }

    /// Extra command-line options sent to the server.
    pub fn options(&self) -> Option<&str> {
        self.options.as_deref()
    }

    /// `host:port`, as passed to a [`Connector`](sql_ring_core::Connector).
    pub fn address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// Builder for [`PgConfig`].
#[derive(Debug, Clone)]
pub struct PgConfigBuilder {
    config: PgConfig,
}

impl PgConfigBuilder {
    /// Set the host. Defaults to `localhost`.
    #[must_use]
    pub fn host(mut self, host: impl Into<String>) -> Self {
        self.config.host = host.into();
        self
    }

    /// Set the port. Defaults to 5432.
    #[must_use]
    pub fn port(mut self, port: u16) -> Self {
        self.config.port = port;
        self
    }

    /// Set the user. Required.
    #[must_use]
    pub fn user(mut self, user: impl Into<String>) -> Self {
        self.config.user = user.into();
        self
    }

    /// Set the password. Only needed when the server asks for one.
    #[must_use]
    pub fn password(mut self, password: impl Into<String>) -> Self {
        self.config.password = Some(password.into());
        self
    }

    /// Set the database. Defaults to the user name on the server side.
    #[must_use]
    pub fn database(mut self, database: impl Into<String>) -> Self {
        self.config.database = Some(database.into());
        self
    }

    /// Set `application_name`. Defaults to `sql-ring`.
    #[must_use]
    pub fn application_name(mut self, name: impl Into<String>) -> Self {
        self.config.application_name = name.into();
        self
    }

    /// Pass extra options to the server (the `options` startup parameter).
    #[must_use]
    pub fn options(mut self, options: impl Into<String>) -> Self {
        self.config.options = Some(options.into());
        self
    }

    /// Validate and produce the configuration.
    ///
    /// # Errors
    ///
    /// Returns [`PgConfigError`] when the host or user is empty or the port is
    /// zero.
    pub fn build(self) -> Result<PgConfig, PgConfigError> {
        let config = self.config;
        if config.host.trim().is_empty() {
            return Err(PgConfigError::EmptyHost);
        }
        if config.user.trim().is_empty() {
            return Err(PgConfigError::EmptyUser);
        }
        if config.port == 0 {
            return Err(PgConfigError::InvalidPort);
        }
        Ok(config)
    }
}
