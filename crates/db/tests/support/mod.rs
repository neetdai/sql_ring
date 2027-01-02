//! Shared mock driver for the core trait tests.
//!
//! The mock has no IO. It records query / cursor / transaction activity in
//! [`MockConnection::state`] so the closure and stream protocols can be asserted.

#![allow(dead_code)]

use ring_orm_db::row::{Deserialize, RowView, ValueRef};
use ring_orm_db::stream::RowCursor;
use ring_orm_db::{Connection, Driver, Error, Executor, Result, Transaction};

pub struct MockDriver;
pub struct MockConfig;
pub struct MockStatement;
pub struct MockParams;

pub struct MockRowView {
    text: String,
}

impl MockRowView {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }
}

impl RowView for MockRowView {
    fn column_count(&self) -> usize {
        1
    }

    fn column_name(&self, index: usize) -> Option<&str> {
        (index == 0).then_some("value")
    }

    fn get(&self, index: usize) -> Option<ValueRef<'_>> {
        if index == 0 {
            Some(ValueRef::Text(self.text.as_str()))
        } else {
            None
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct MockModel(pub String);

impl<'row> Deserialize<'row> for MockModel {
    fn deserialize<R: RowView + ?Sized>(row: &'row R) -> Result<Self> {
        match row.get(0) {
            Some(ValueRef::Text(text)) => Ok(Self(text.to_owned())),
            _ => Err(Error::TypeMismatch {
                expected: "text",
                actual: "non-text",
            }),
        }
    }
}

/// A model that always fails to decode, used to assert cursor cleanup on decode errors.
pub struct RejectingModel;

impl<'row> Deserialize<'row> for RejectingModel {
    fn deserialize<R: RowView + ?Sized>(_row: &'row R) -> Result<Self> {
        Err(Error::TypeMismatch {
            expected: "never",
            actual: "anything",
        })
    }
}

#[derive(Default)]
pub struct MockState {
    pub in_transaction: bool,
    pub executed: u32,
    pub cursors_closed: u32,
    pub rows: Vec<String>,
    pub commits: u32,
    pub rollbacks: u32,
    pub fail_begin: bool,
    pub fail_commit: bool,
    pub fail_rollback: bool,
}

#[derive(Default)]
pub struct MockConnection {
    pub state: MockState,
}

pub struct MockTransaction<'a> {
    pub connection: &'a mut MockConnection,
}

pub struct MockCursor<'a> {
    connection: &'a mut MockConnection,
    rows: Vec<String>,
    index: usize,
}

impl<'a> RowCursor for MockCursor<'a> {
    type Row<'b>
        = MockRowView
    where
        Self: 'b;

    async fn next(&mut self) -> Result<Option<Self::Row<'_>>> {
        let Some(text) = self.rows.get(self.index) else {
            return Ok(None);
        };
        let text = text.clone();
        self.index += 1;
        Ok(Some(MockRowView::new(text)))
    }

    async fn close(self) -> Result<()> {
        self.connection.state.cursors_closed += 1;
        Ok(())
    }
}

impl Driver for MockDriver {
    type Connection = MockConnection;
    type Config = MockConfig;
    type Dialect = ();
    type Statement<'a> = MockStatement;
    type Params<'a> = MockParams;
    type Row<'a> = MockRowView;

    async fn connect(_config: &MockConfig) -> Result<Self::Connection> {
        Ok(MockConnection::default())
    }
}

impl Connection for MockConnection {
    type Driver = MockDriver;
    type Transaction<'a> = MockTransaction<'a>;

    async fn ping(&mut self) -> Result<()> {
        Ok(())
    }

    async fn reset(&mut self) -> Result<()> {
        self.state.in_transaction = false;
        Ok(())
    }

    fn is_usable(&self) -> bool {
        true
    }

    async fn close(&mut self) -> Result<()> {
        Ok(())
    }
}

impl<'a> Transaction<'a> for MockTransaction<'a> {
    type Connection = MockConnection;

    async fn begin(connection: &'a mut MockConnection) -> Result<Self> {
        if connection.state.fail_begin {
            return Err(Error::Database {
                code: None,
                message: "begin failed".into(),
            });
        }
        connection.state.in_transaction = true;
        Ok(Self { connection })
    }

    async fn commit(self) -> Result<()> {
        if self.connection.state.fail_commit {
            return Err(Error::Database {
                code: None,
                message: "commit failed".into(),
            });
        }
        self.connection.state.in_transaction = false;
        self.connection.state.commits += 1;
        Ok(())
    }

    async fn rollback(self) -> Result<()> {
        if self.connection.state.fail_rollback {
            return Err(Error::Database {
                code: None,
                message: "rollback failed".into(),
            });
        }
        self.connection.state.in_transaction = false;
        self.connection.state.rollbacks += 1;
        Ok(())
    }
}

impl<'a> Executor<'a> for &'a mut MockConnection {
    type Connection = MockConnection;
    type Cursor = MockCursor<'a>;

    async fn fetch_cursor<'q>(
        self,
        _statement: <MockDriver as Driver>::Statement<'q>,
        _params: <MockDriver as Driver>::Params<'q>,
    ) -> Result<Self::Cursor> {
        let rows = self.state.rows.clone();
        self.state.executed += 1;
        Ok(MockCursor {
            connection: self,
            rows,
            index: 0,
        })
    }
}

impl<'a> Executor<'a> for &'a mut MockTransaction<'_> {
    type Connection = MockConnection;
    type Cursor = MockCursor<'a>;

    async fn fetch_cursor<'q>(
        self,
        _statement: <MockDriver as Driver>::Statement<'q>,
        _params: <MockDriver as Driver>::Params<'q>,
    ) -> Result<Self::Cursor> {
        let rows = self.connection.state.rows.clone();
        self.connection.state.executed += 1;
        let connection = &mut *self.connection;
        Ok(MockCursor {
            connection,
            rows,
            index: 0,
        })
    }
}

pub fn block_on<F: std::future::Future>(future: F) -> F::Output {
    compio::runtime::Runtime::new()
        .expect("create compio runtime")
        .block_on(future)
}
