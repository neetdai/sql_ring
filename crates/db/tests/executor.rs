//! Behavioral tests for the executor fetch methods and result streams.

mod support;

use ring_orm_db::{Connection, Driver, Error, Executor};
use support::{
    MockConfig, MockDriver, MockModel, MockParams, MockStatement, RejectingModel, block_on,
};

#[test]
fn fetch_all_returns_rows_and_closes_cursor() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["a".into(), "b".into()];
        let rows = connection
            .get_mut_executor()
            .fetch_all::<Vec<MockModel>>(MockStatement, MockParams)
            .await?;
        assert_eq!(
            rows,
            vec![
                MockModel { value: "a".into() },
                MockModel { value: "b".into() }
            ]
        );
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("fetch_all should return rows");
}

#[test]
fn fetch_all_closes_cursor_when_decoding_fails() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["a".into()];
        let result = connection
            .get_mut_executor()
            .fetch_all::<Vec<RejectingModel>>(MockStatement, MockParams)
            .await;
        assert!(matches!(result, Err(Error::Decode(_))));
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("fetch_all decode failure");
}

#[test]
fn fetch_one_returns_the_first_row_and_closes_cursor() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["first".into(), "second".into()];
        let row = connection
            .get_mut_executor()
            .fetch_one::<MockModel>(MockStatement, MockParams)
            .await?;
        assert_eq!(
            row,
            MockModel {
                value: "first".into()
            }
        );
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("fetch_one should return the first row");
}

#[test]
fn fetch_one_returns_not_found_for_an_empty_result() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        let result = connection
            .get_mut_executor()
            .fetch_one::<MockModel>(MockStatement, MockParams)
            .await;
        assert!(matches!(result, Err(Error::NotFound)));
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("fetch_one empty result");
}

#[test]
fn fetch_stream_map_processes_rows_and_closes_cursor() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["a".into(), "b".into()];
        let stream = connection
            .get_mut_executor()
            .fetch_stream::<MockModel>(MockStatement, MockParams)
            .await?;
        let mapped = stream
            .map(async |row| -> Result<String, Error> { Ok(row.value.to_uppercase()) })
            .await?;
        assert_eq!(mapped, vec!["A".to_string(), "B".to_string()]);
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("fetch_stream map");
}

#[test]
fn fetch_stream_map_closes_cursor_when_the_closure_fails() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["a".into(), "b".into()];
        let stream = connection
            .get_mut_executor()
            .fetch_stream::<MockModel>(MockStatement, MockParams)
            .await?;
        let result = stream
            .map(async |row| -> Result<(), Error> {
                if row.value == "b" {
                    Err(Error::Database {
                        code: None,
                        message: "boom".into(),
                    })
                } else {
                    Ok(())
                }
            })
            .await;
        assert!(matches!(result, Err(Error::Database { .. })));
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("fetch_stream map closure failure");
}

#[test]
fn fetch_stream_can_be_consumed_manually_and_closed() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["a".into()];
        let mut stream = connection
            .get_mut_executor()
            .fetch_stream::<MockModel>(MockStatement, MockParams)
            .await?;
        let first = stream.next().await?;
        assert_eq!(first, Some(MockModel { value: "a".into() }));
        assert_eq!(stream.next().await?, None);
        stream.close().await?;
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("manual stream consumption");
}

#[test]
fn fetch_stream_abort_closes_cursor() {
    block_on(async {
        let mut connection = MockDriver::connect(&MockConfig).await?;
        connection.state.rows = vec!["a".into()];
        let stream = connection
            .get_mut_executor()
            .fetch_stream::<MockModel>(MockStatement, MockParams)
            .await?;
        stream.abort().await?;
        assert_eq!(connection.state.cursors_closed, 1);
        Ok::<(), Error>(())
    })
    .expect("stream abort");
}
