//! Behavioral tests for the closure-scoped transaction protocol.

mod support;

use ring_orm_db::{Connection, Driver, Error, Executor, Result, Transaction};
use support::{MockConfig, MockDriver, MockModel, MockParams, MockStatement, block_on};

#[test]
fn ok_closure_commits_and_returns_value() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["row".into()];
        let value = connection
            .begin_transaction(async |transaction| -> Result<u32> {
                let rows = transaction
                    .fetch_all::<Vec<MockModel>>(MockStatement, MockParams)
                    .await?;
                assert_eq!(
                    rows,
                    vec![MockModel {
                        value: "row".into()
                    }]
                );
                Ok(42)
            })
            .await?;
        assert_eq!(value, 42);
        assert!(!connection.state.in_transaction);
        assert_eq!(connection.state.commits, 1);
        assert_eq!(connection.state.rollbacks, 0);
        assert_eq!(connection.state.executed, 1);
        assert_eq!(connection.state.cursors_closed, 1);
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
                let _ = transaction
                    .fetch_all::<Vec<MockModel>>(MockStatement, MockParams)
                    .await?;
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
                    let _ = transaction
                        .fetch_all::<Vec<MockModel>>(MockStatement, MockParams)
                        .await?;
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
                let _ = transaction
                    .fetch_all::<Vec<MockModel>>(MockStatement, MockParams)
                    .await?;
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

#[test]
fn transaction_can_run_multiple_queries_through_get_mut_executor() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["row".into()];
        let value = connection
            .begin_transaction(async |transaction| -> Result<u32> {
                let first = transaction
                    .get_mut_executor()
                    .fetch_all::<Vec<MockModel>>(MockStatement, MockParams)
                    .await?;
                let second = transaction
                    .get_mut_executor()
                    .fetch_all::<Vec<MockModel>>(MockStatement, MockParams)
                    .await?;
                assert_eq!(first, second);
                Ok(2)
            })
            .await?;
        assert_eq!(value, 2);
        assert_eq!(connection.state.executed, 2);
        assert_eq!(connection.state.cursors_closed, 2);
        assert_eq!(connection.state.commits, 1);
        Ok::<(), Error>(())
    })
    .expect("multiple queries in a transaction");
}
