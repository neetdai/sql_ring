//! The PostgreSQL client: queries, transactions and pool-facing lifecycle.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use bytes::BytesMut;
use fallible_iterator::FallibleIterator;
use postgres_protocol::message::backend::{Message, ParameterStatusBody};
use postgres_protocol::message::frontend;
use postgres_types::{ToSql, Type};
use sql_ring_core::{Connection, Io};

use crate::auth;
use crate::config::PgConfig;
use crate::error::{DbError, PgError};
use crate::row::{Column, QueryResult, Row, columns_from};
use crate::stream::PgStream;

/// How many translated SQL strings a connection remembers the parameter types
/// of. Prepared statements themselves are unnamed and re-parsed per query, so
/// the cache only avoids a `Describe` round trip.
const MAX_CACHED_STATEMENTS: usize = 32;

/// PostgreSQL's `ReadyForQuery` status byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionStatus {
    /// No transaction in progress.
    Idle,
    /// Inside a transaction block.
    InTransaction,
    /// Inside a transaction block that has failed and only accepts `ROLLBACK`.
    Failed,
}

impl TransactionStatus {
    fn from_byte(status: u8) -> Self {
        match status {
            b'T' => Self::InTransaction,
            b'E' => Self::Failed,
            _ => Self::Idle,
        }
    }
}

/// A connection to one PostgreSQL server.
///
/// Implements [`Connection`] so it can be pooled, and offers the query surface
/// on top: [`query`](Self::query) with binary parameters and typed rows,
/// [`execute`](Self::execute) for statements whose rows are not interesting,
/// and [`begin`](Self::begin) for transactions.
pub struct PgClient<I: Io> {
    config: PgConfig,
    stream: PgStream<I>,
    status: u8,
    parameters: HashMap<String, String>,
    backend_key: Option<(i32, i32)>,
    statements: HashMap<String, Arc<[Type]>>,
    statement_order: VecDeque<String>,
    dirty: bool,
    broken: bool,
}

impl<I: Io> std::fmt::Debug for PgClient<I> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgClient")
            .field("config", &self.config)
            .field("status", &TransactionStatus::from_byte(self.status))
            .field("broken", &self.broken)
            .field("parameters", &self.parameters.len())
            .finish_non_exhaustive()
    }
}

impl<I: Io> PgClient<I> {
    /// Complete the PostgreSQL handshake over an already connected transport.
    ///
    /// # Errors
    ///
    /// Returns [`PgError::Auth`] for credential/mechanism failures,
    /// [`PgError::Db`] when the server rejects the session, and
    /// [`PgError::Io`]/[`PgError::Protocol`] for transport problems.
    pub async fn connect_with(io: I, config: PgConfig) -> Result<Self, PgError> {
        let mut stream = PgStream::new(io);
        let startup = auth::startup(&mut stream, &config).await?;
        Ok(Self {
            config,
            stream,
            status: startup.status,
            parameters: startup.parameters,
            backend_key: startup.backend_key,
            statements: HashMap::new(),
            statement_order: VecDeque::new(),
            dirty: false,
            broken: false,
        })
    }

    /// The configuration this connection was opened with.
    pub fn config(&self) -> &PgConfig {
        &self.config
    }

    /// Whether the connection can still be used.
    pub fn is_broken(&self) -> bool {
        self.broken
    }

    /// The transaction state reported by the last `ReadyForQuery`.
    pub fn transaction_status(&self) -> TransactionStatus {
        TransactionStatus::from_byte(self.status)
    }

    /// A server parameter reported during startup (`server_version`,
    /// `client_encoding`, ...).
    pub fn parameter(&self, name: &str) -> Option<&str> {
        self.parameters.get(name).map(String::as_str)
    }

    /// The server's backend key, useful for query cancellation.
    pub fn backend_key(&self) -> Option<(i32, i32)> {
        self.backend_key
    }

    /// Run a query with binary parameters and typed rows.
    ///
    /// Parameters are serialised with [`ToSql`] and rows decoded with
    /// [`postgres_types::FromSql`]. The first execution of a given SQL string
    /// costs one extra round trip to learn its parameter types; later ones are
    /// a single round trip.
    ///
    /// # Errors
    ///
    /// Returns [`PgError::Db`] when the server rejects the query (with the
    /// SQLSTATE preserved), [`PgError::Encode`] when a parameter cannot be
    /// serialised, and a transport/protocol error otherwise.
    pub async fn query(
        &mut self,
        sql: &str,
        params: &[&dyn ToSql],
    ) -> Result<QueryResult, PgError> {
        let types = self.param_types(sql).await?;
        if types.len() != params.len() {
            return Err(PgError::Encode(format!(
                "`{sql}` expects {} parameter(s) but {} were supplied",
                types.len(),
                params.len()
            )));
        }

        let formats = std::iter::repeat_n(1i16, params.len());
        let values = params.iter().zip(types.iter());
        let parse_types = types.iter().map(Type::oid);
        self.send(|buffer| {
            frontend::parse("", sql, parse_types, buffer).map_err(PgError::from)?;
            frontend::bind(
                "",
                "",
                formats,
                values,
                // `postgres-protocol` and `postgres-types` each define `IsNull`;
                // map between them exactly as `tokio-postgres` does.
                |(param, ty), buffer| {
                    param
                        .to_sql_checked(ty, buffer)
                        .map(|is_null| match is_null {
                            postgres_types::IsNull::No => postgres_protocol::IsNull::No,
                            postgres_types::IsNull::Yes => postgres_protocol::IsNull::Yes,
                        })
                },
                std::iter::once(1i16),
                buffer,
            )
            .map_err(|error| {
                // `BindError` exposes no formatting, so describe its variants.
                PgError::Encode(match error {
                    frontend::BindError::Conversion(error) => error.to_string(),
                    frontend::BindError::Serialization(error) => error.to_string(),
                })
            })?;
            frontend::describe(b'P', "", buffer).map_err(PgError::from)?;
            frontend::execute("", 0, buffer).map_err(PgError::from)?;
            frontend::sync(buffer);
            Ok(())
        })
        .await?;

        self.collect_rows().await
    }

    /// Execute one or more statements, ignoring any rows they return.
    ///
    /// This is the simple-query protocol: statements run in text mode, so it
    /// suits DDL and scripts. Use [`query`](Self::query) when row values are
    /// needed.
    ///
    /// Returns the number of rows the last command affected.
    ///
    /// # Errors
    ///
    /// Returns [`PgError::Db`] when the server rejects a statement.
    pub async fn execute(&mut self, sql: &str) -> Result<u64, PgError> {
        self.send(|buffer| frontend::query(sql, buffer).map_err(PgError::from))
            .await?;
        let result = self.collect_simple_results().await?;
        Ok(result.affected_rows())
    }

    /// Start a transaction block.
    ///
    /// The returned guard borrows the connection. Dropping it without
    /// [`commit`](Transaction::commit) or [`rollback`](Transaction::rollback)
    /// marks the session dirty; the pool then runs `ROLLBACK` before handing
    /// the connection to another caller.
    ///
    /// # Errors
    ///
    /// Returns a driver error if `BEGIN` fails.
    pub async fn begin(&mut self) -> Result<Transaction<'_, I>, PgError> {
        self.execute("BEGIN").await?;
        Ok(Transaction {
            client: self,
            finished: false,
        })
    }

    // ----- internals -----------------------------------------------------

    async fn send<F>(&mut self, encode: F) -> Result<(), PgError>
    where
        F: FnOnce(&mut BytesMut) -> Result<(), PgError>,
    {
        match self.stream.send(encode).await {
            Ok(()) => Ok(()),
            Err(error) => {
                self.broken = true;
                Err(error)
            }
        }
    }

    async fn next_message(&mut self) -> Result<Message, PgError> {
        match self.stream.read_message().await {
            Ok(message) => Ok(message),
            Err(error) => {
                self.broken = true;
                Err(error)
            }
        }
    }

    async fn param_types(&mut self, sql: &str) -> Result<Arc<[Type]>, PgError> {
        if let Some(types) = self.statements.get(sql) {
            return Ok(Arc::clone(types));
        }
        let types = self.describe(sql).await?;
        self.cache_statement(sql, Arc::clone(&types));
        Ok(types)
    }

    /// Learn a statement's parameter types with `Parse`+`Describe`+`Sync`.
    async fn describe(&mut self, sql: &str) -> Result<Arc<[Type]>, PgError> {
        self.send(|buffer| {
            frontend::parse("", sql, std::iter::empty(), buffer).map_err(PgError::from)?;
            frontend::describe(b'S', "", buffer).map_err(PgError::from)?;
            frontend::sync(buffer);
            Ok(())
        })
        .await?;

        let mut types = Vec::new();
        let mut error = None;
        loop {
            match self.next_message().await? {
                Message::ParseComplete
                | Message::NoData
                | Message::RowDescription(_)
                | Message::NoticeResponse(_) => {}
                Message::ParameterDescription(body) => {
                    let mut parameters = body.parameters();
                    while let Some(oid) = parameters
                        .next()
                        .map_err(|error| PgError::Protocol(error.to_string()))?
                    {
                        types.push(crate::row::column_type(oid));
                    }
                }
                Message::ErrorResponse(body) => error = Some(DbError::from_body(&body)),
                Message::ReadyForQuery(body) => {
                    self.status = body.status();
                    break;
                }
                _ => {
                    self.broken = true;
                    return Err(PgError::Protocol(
                        "unexpected message while describing a statement".to_owned(),
                    ));
                }
            }
        }
        match error {
            Some(error) => Err(error.into()),
            None => Ok(types.into()),
        }
    }

    fn cache_statement(&mut self, sql: &str, types: Arc<[Type]>) {
        if self.statements.len() >= MAX_CACHED_STATEMENTS {
            if let Some(oldest) = self.statement_order.pop_front() {
                self.statements.remove(&oldest);
            }
        }
        if self.statements.insert(sql.to_owned(), types).is_none() {
            self.statement_order.push_back(sql.to_owned());
        }
    }

    /// Read `ParseComplete` … `ReadyForQuery` of an extended query.
    async fn collect_rows(&mut self) -> Result<QueryResult, PgError> {
        let mut columns: Option<Arc<[Column]>> = None;
        let mut rows = Vec::new();
        let mut command_tag = None;
        let mut db_error: Option<DbError> = None;

        loop {
            match self.next_message().await? {
                Message::ParseComplete
                | Message::BindComplete
                | Message::NoData
                | Message::EmptyQueryResponse
                | Message::NoticeResponse(_)
                | Message::NotificationResponse(_) => {}
                Message::RowDescription(body) => columns = Some(columns_from(&body)?),
                Message::DataRow(body) => {
                    let columns = columns.clone().ok_or_else(|| {
                        PgError::Protocol("the server sent a row before its description".to_owned())
                    })?;
                    rows.push(Row::from_body(columns, &body)?);
                }
                Message::CommandComplete(body) => {
                    command_tag = Some(
                        body.tag()
                            .map_err(|error| PgError::Protocol(error.to_string()))?
                            .to_owned(),
                    );
                }
                Message::ErrorResponse(body) => db_error = Some(DbError::from_body(&body)),
                Message::ParameterStatus(body) => self.apply_parameter(&body)?,
                Message::ReadyForQuery(body) => {
                    self.status = body.status();
                    break;
                }
                _ => {
                    self.broken = true;
                    return Err(PgError::Protocol(
                        "unexpected message while executing a query".to_owned(),
                    ));
                }
            }
        }

        match db_error {
            Some(error) => Err(error.into()),
            None => Ok(QueryResult::new(rows, command_tag)),
        }
    }

    /// Read the response to a simple query, discarding row values.
    async fn collect_simple_results(&mut self) -> Result<QueryResult, PgError> {
        let mut command_tag = None;
        let mut db_error: Option<DbError> = None;

        loop {
            match self.next_message().await? {
                Message::RowDescription(_)
                | Message::DataRow(_)
                | Message::NoData
                | Message::EmptyQueryResponse
                | Message::NoticeResponse(_)
                | Message::NotificationResponse(_) => {}
                Message::CommandComplete(body) => {
                    command_tag = Some(
                        body.tag()
                            .map_err(|error| PgError::Protocol(error.to_string()))?
                            .to_owned(),
                    );
                }
                Message::ErrorResponse(body) => db_error = Some(DbError::from_body(&body)),
                Message::ParameterStatus(body) => self.apply_parameter(&body)?,
                Message::ReadyForQuery(body) => {
                    self.status = body.status();
                    break;
                }
                _ => {
                    self.broken = true;
                    return Err(PgError::Protocol(
                        "unexpected message while executing a statement".to_owned(),
                    ));
                }
            }
        }

        match db_error {
            Some(error) => Err(error.into()),
            None => Ok(QueryResult::new(Vec::new(), command_tag)),
        }
    }

    fn apply_parameter(&mut self, body: &ParameterStatusBody) -> Result<(), PgError> {
        let name = body
            .name()
            .map_err(|error| PgError::Protocol(error.to_string()))?;
        let value = body
            .value()
            .map_err(|error| PgError::Protocol(error.to_string()))?;
        self.parameters.insert(name.to_owned(), value.to_owned());
        Ok(())
    }
}

impl<I: Io> Connection for PgClient<I> {
    type Error = PgError;

    fn is_usable(&self) -> bool {
        !self.broken
    }

    fn needs_reset(&self) -> bool {
        self.dirty || self.status != b'I'
    }

    async fn ping(&mut self) -> Result<(), Self::Error> {
        self.execute("SELECT 1").await.map(|_| ())
    }

    async fn reset(&mut self) -> Result<(), Self::Error> {
        if self.status != b'I' {
            // Works both for an open transaction and for a failed one (`E`),
            // where ROLLBACK is the only accepted statement.
            self.execute("ROLLBACK").await?;
        }
        self.dirty = false;
        self.statements.clear();
        self.statement_order.clear();
        Ok(())
    }

    async fn close(mut self) -> Result<(), Self::Error> {
        self.send(|buffer| {
            frontend::terminate(buffer);
            Ok(())
        })
        .await?;
        self.stream.shutdown().await
    }
}

/// An open transaction, borrowed from its [`PgClient`].
#[derive(Debug)]
pub struct Transaction<'a, I: Io> {
    client: &'a mut PgClient<I>,
    finished: bool,
}

impl<I: Io> Transaction<'_, I> {
    /// Run a query inside the transaction.
    ///
    /// # Errors
    ///
    /// Propagates driver errors.
    pub async fn query(
        &mut self,
        sql: &str,
        params: &[&dyn ToSql],
    ) -> Result<QueryResult, PgError> {
        self.client.query(sql, params).await
    }

    /// Run a statement inside the transaction.
    ///
    /// # Errors
    ///
    /// Propagates driver errors.
    pub async fn execute(&mut self, sql: &str) -> Result<u64, PgError> {
        self.client.execute(sql).await
    }

    /// Commit the transaction.
    ///
    /// # Errors
    ///
    /// Propagates driver errors; a failed commit leaves the connection
    /// reclaimable, because the server reports the transaction state.
    pub async fn commit(mut self) -> Result<(), PgError> {
        self.client.execute("COMMIT").await?;
        self.finished = true;
        Ok(())
    }

    /// Roll the transaction back.
    ///
    /// # Errors
    ///
    /// Propagates driver errors.
    pub async fn rollback(mut self) -> Result<(), PgError> {
        self.client.execute("ROLLBACK").await?;
        self.finished = true;
        Ok(())
    }
}

impl<I: Io> Drop for Transaction<'_, I> {
    fn drop(&mut self) {
        if !self.finished {
            // Without `finish`, the server still has an open transaction. Mark
            // the session dirty so the pool issues ROLLBACK before reuse.
            self.client.dirty = true;
        }
    }
}
