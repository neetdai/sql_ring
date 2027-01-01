//! Compile-time and behavioral tests for the core trait skeleton.
//!
//! The mock driver below implements every trait without any IO. Its transaction records
//! begin / commit / rollback on the connection so the closure protocol can be asserted:
//! `Ok` commits and `Err` rolls back.

use ring_orm_db::{Connection, Driver, Error, Executor, Result, Transaction};

struct MockDriver;
struct MockConfig;
struct MockStatement;
struct MockParams;
struct MockRow;
struct MockStream;

#[derive(Default)]
struct MockState {
    in_transaction: bool,
    executed: u32,
    commits: u32,
    rollbacks: u32,
    fail_begin: bool,
    fail_commit: bool,
    fail_rollback: bool,
}

#[derive(Default)]
struct MockConnection {
    state: MockState,
}

struct MockTransaction<'a> {
    connection: &'a mut MockConnection,
}

impl Driver for MockDriver {
    type Connection = MockConnection;
    type Config = MockConfig;
    type Dialect = ();
    type Statement<'a> = MockStatement;
    type Params<'a> = MockParams;
    type Row<'a> = MockRow;
    type FetchStream<'a> = MockStream;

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

impl Executor<MockConnection> for MockConnection {
    async fn execute<'a>(
        &'a mut self,
        _statement: <MockDriver as Driver>::Statement<'a>,
        _params: <MockDriver as Driver>::Params<'a>,
    ) -> Result<<MockDriver as Driver>::FetchStream<'a>> {
        self.state.executed += 1;
        Ok(MockStream)
    }
}

impl<'a> Executor<MockConnection> for MockTransaction<'a> {
    async fn execute<'b>(
        &'b mut self,
        _statement: <MockDriver as Driver>::Statement<'b>,
        _params: <MockDriver as Driver>::Params<'b>,
    ) -> Result<<MockDriver as Driver>::FetchStream<'b>> {
        self.connection.state.executed += 1;
        Ok(MockStream)
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    compio::runtime::Runtime::new()
        .expect("create compio runtime")
        .block_on(future)
}

#[test]
fn ok_closure_commits_and_returns_value() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        let value = connection
            .begin_transaction(async |transaction| -> Result<u32> {
                let _ = transaction.execute(MockStatement, MockParams).await?;
                Ok(42)
            })
            .await?;
        assert_eq!(value, 42);
        assert!(!connection.state.in_transaction);
        assert_eq!(connection.state.commits, 1);
        assert_eq!(connection.state.rollbacks, 0);
        assert_eq!(connection.state.executed, 1);
        Ok::<(), Error>(())
    })
    .expect("transaction should commit");
}

#[test]
fn err_closure_rolls_back_and_returns_the_closure_error() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        let result = connection
            .begin_transaction(async |transaction| -> Result<()> {
                let _ = transaction.execute(MockStatement, MockParams).await?;
                Err(Error::Database {
                    code: None,
                    message: "boom".into(),
                })
            })
            .await;
        assert!(matches!(result, Err(Error::Database { .. })));
        assert!(!connection.state.in_transaction);
        assert_eq!(connection.state.rollbacks, 1);
        assert_eq!(connection.state.commits, 0);
        Ok::<(), Error>(())
    })
    .expect("transaction should roll back");
}

#[derive(Debug)]
struct BusinessError;

impl From<Error> for BusinessError {
    fn from(_: Error) -> Self {
        Self
    }
}

#[test]
fn closure_error_type_can_be_custom() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        let value = connection
            .begin_transaction(
                async |transaction| -> std::result::Result<u32, BusinessError> {
                    let _ = transaction.execute(MockStatement, MockParams).await?;
                    Ok(7)
                },
            )
            .await?;
        assert_eq!(value, 7);
        Ok::<(), BusinessError>(())
    })
    .expect("custom error transaction");
}

#[test]
fn begin_failure_is_propagated_and_closure_does_not_run() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.fail_begin = true;
        let result = connection
            .begin_transaction(async |transaction| -> Result<()> {
                let _ = transaction.execute(MockStatement, MockParams).await?;
                Ok(())
            })
            .await;
        assert!(matches!(result, Err(Error::Database { .. })));
        assert!(!connection.state.in_transaction);
        assert_eq!(connection.state.executed, 0);
        Ok::<(), Error>(())
    })
    .expect("begin failure test");
}

#[test]
fn commit_failure_is_propagated() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.fail_commit = true;
        let result = connection
            .begin_transaction(async |_transaction| -> Result<()> { Ok(()) })
            .await;
        assert!(matches!(result, Err(Error::Database { .. })));
        assert!(
            connection.state.in_transaction,
            "failed commit leaves the connection dirty"
        );
        assert_eq!(connection.state.commits, 0);
        Ok::<(), Error>(())
    })
    .expect("commit failure test");
}

#[test]
fn rollback_failure_is_propagated() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.fail_rollback = true;
        let result = connection
            .begin_transaction(async |_transaction| -> Result<()> {
                Err(Error::Database {
                    code: None,
                    message: "business error".into(),
                })
            })
            .await;
        let Err(Error::Database { message, .. }) = result else {
            panic!("expected a database error");
        };
        assert_eq!(message, "rollback failed");
        assert!(connection.state.in_transaction);
        Ok::<(), Error>(())
    })
    .expect("rollback failure test");
}
