//! Result rows and columns.
//!
//! Values arrive in PostgreSQL's binary format and are decoded lazily through
//! [`postgres_types::FromSql`], so the driver reuses the same conversion traits
//! as every other Rust PostgreSQL client.

use std::sync::Arc;

use bytes::Bytes;
use fallible_iterator::FallibleIterator;
use postgres_protocol::message::backend::{DataRowBody, RowDescriptionBody};
use postgres_types::{FromSql, Kind, Oid, Type};

use crate::error::PgError;

/// A column of a result set.
#[derive(Debug, Clone)]
pub struct Column {
    name: String,
    type_: Type,
}

impl Column {
    /// The column name as reported by the server.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The PostgreSQL type of the column.
    pub fn type_(&self) -> &Type {
        &self.type_
    }
}

/// Resolve an OID to a [`Type`], inventing a placeholder for unknown ones.
///
/// Custom enum/composite types have OIDs this driver does not know statically.
/// Keeping the OID lets a `FromSql` implementation that accepts the type by
/// name still work, instead of failing at parse time.
pub(crate) fn column_type(oid: Oid) -> Type {
    Type::from_oid(oid).unwrap_or_else(|| {
        Type::new(
            format!("unknown(oid {oid})"),
            oid,
            Kind::Simple,
            "public".to_owned(),
        )
    })
}

/// Decode the `RowDescription` of a result set.
pub(crate) fn columns_from(body: &RowDescriptionBody) -> Result<Arc<[Column]>, PgError> {
    let mut fields = body.fields();
    let mut columns = Vec::new();
    while let Some(field) = fields
        .next()
        .map_err(|error| PgError::Protocol(format!("invalid RowDescription: {error}")))?
    {
        columns.push(Column {
            name: field.name().to_owned(),
            type_: column_type(field.type_oid()),
        });
    }
    Ok(columns.into())
}

/// One row of a result set.
///
/// Values are shared with the receive buffer through [`Bytes`], so decoding a
/// row does not copy its payload.
#[derive(Debug, Clone)]
pub struct Row {
    columns: Arc<[Column]>,
    values: Vec<Option<Bytes>>,
}

impl Row {
    pub(crate) fn from_body(columns: Arc<[Column]>, body: &DataRowBody) -> Result<Self, PgError> {
        let storage = body.buffer_bytes();
        let mut ranges = body.ranges();
        let mut values = Vec::with_capacity(columns.len());
        while let Some(range) = ranges
            .next()
            .map_err(|error| PgError::Protocol(format!("invalid DataRow: {error}")))?
        {
            // `slice` keeps the buffer alive by refcount; no copy.
            values.push(range.map(|range| storage.slice(range)));
        }
        if values.len() != columns.len() {
            return Err(PgError::Protocol(format!(
                "row has {} values but the result has {} columns",
                values.len(),
                columns.len()
            )));
        }
        Ok(Self { columns, values })
    }

    /// Number of columns.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the row has no columns.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The result-set columns.
    pub fn columns(&self) -> &[Column] {
        &self.columns
    }

    /// The column at `index`, if it exists.
    pub fn column(&self, index: usize) -> Option<&Column> {
        self.columns.get(index)
    }

    /// Whether the value at `index` is SQL `NULL`.
    pub fn is_null(&self, index: usize) -> bool {
        self.values.get(index).is_none_or(Option::is_none)
    }

    /// Decode the value at `index`.
    ///
    /// # Errors
    ///
    /// Returns [`PgError::Decode`] when the Rust type does not match the column
    /// type, and a protocol error when `index` is out of bounds.
    pub fn get<'a, T: FromSql<'a>>(&'a self, index: usize) -> Result<T, PgError> {
        let column = self.columns.get(index).ok_or_else(|| {
            PgError::Protocol(format!(
                "column index {index} is out of bounds (row has {} columns)",
                self.columns.len()
            ))
        })?;
        match self.values.get(index).and_then(Option::as_ref) {
            Some(raw) => {
                T::from_sql(&column.type_, raw).map_err(|error| PgError::Decode(error.to_string()))
            }
            None => {
                T::from_sql_null(&column.type_).map_err(|error| PgError::Decode(error.to_string()))
            }
        }
    }
}

/// The outcome of a query.
#[derive(Debug, Clone, Default)]
pub struct QueryResult {
    rows: Vec<Row>,
    command_tag: Option<String>,
}

impl QueryResult {
    pub(crate) fn new(rows: Vec<Row>, command_tag: Option<String>) -> Self {
        Self { rows, command_tag }
    }

    /// The rows returned, in server order.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Consume the result and yield its rows.
    pub fn into_rows(self) -> Vec<Row> {
        self.rows
    }

    /// The command tag the server sent (`SELECT 5`, `CREATE TABLE`, ...).
    pub fn command_tag(&self) -> Option<&str> {
        self.command_tag.as_deref()
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether the query returned no rows.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Rows affected, parsed from the command tag.
    ///
    /// `INSERT 0 3` yields `3`, `UPDATE 2` yields `2`, and utility statements
    /// such as `CREATE TABLE` yield `0`.
    pub fn affected_rows(&self) -> u64 {
        self.command_tag
            .as_deref()
            .and_then(|tag| tag.rsplit(' ').next())
            .and_then(|count| count.parse().ok())
            .unwrap_or(0)
    }
}
