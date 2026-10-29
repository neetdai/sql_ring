//! PostgreSQL protocol tests.
//!
//! A [`Duplex`] transports real wire bytes to a scripted server, so the tests
//! cover the actual client/server exchange: authentication (trust, MD5 and a
//! full SCRAM verification), extended queries with binary parameters, typed row
//! decoding, SQLSTATE errors and transaction bookkeeping.

mod support;

use futures_util::future::join;
use sql_ring_core::Connection;
use sql_ring_postgres::types::Type;
use sql_ring_postgres::{PgClient, PgConfig, PgError, TransactionStatus};
use sql_ring_testkit::{Duplex, block_on};
use support::{FakeColumn, FakeServer, ScramServer, error_response, frame};

fn oid(type_: &Type) -> i32 {
    i32::try_from(type_.oid()).expect("OID fits in i32")
}

#[test]
fn trust_authentication_records_session_parameters() {
    let (client_io, server_io) = Duplex::pair();

    let server = async move {
        let mut server = FakeServer::new(server_io);
        let parameters = server.read_startup().await;
        assert_eq!(
            parameters
                .iter()
                .find(|(k, _)| k == "user")
                .map(|(_, v)| v.as_str()),
            Some("app")
        );
        assert_eq!(
            parameters
                .iter()
                .find(|(k, _)| k == "database")
                .map(|(_, v)| v.as_str()),
            Some("app")
        );
        assert_eq!(
            parameters
                .iter()
                .find(|(k, _)| k == "application_name")
                .map(|(_, v)| v.as_str()),
            Some("sql-ring")
        );
        server.finish_trusted_startup().await;
    };

    let client = async move {
        let config = PgConfig::builder()
            .user("app")
            .database("app")
            .build()
            .expect("valid configuration");
        let client = PgClient::connect_with(client_io, config)
            .await
            .expect("startup succeeds");

        assert_eq!(client.parameter("server_version"), Some("16.0"));
        assert_eq!(client.backend_key(), Some((4242, 99)));
        assert_eq!(client.transaction_status(), TransactionStatus::Idle);
        assert!(!client.needs_reset());
    };

    block_on(join(client, server));
}

#[test]
fn md5_authentication_answers_the_challenge() {
    let salt = [0x2a, 0x3d, 0x8f, 0xe0];
    let (client_io, server_io) = Duplex::pair();

    let server = async move {
        let mut server = FakeServer::new(server_io);
        server.read_startup().await;
        server.send(support::auth_md5(salt)).await;
        let password = server.read_password().await;
        assert_eq!(password, support::expected_md5("app", "secret", salt));
        server
            .send_all(vec![support::auth_ok(), support::ready(b'I')])
            .await;
    };

    let client = async move {
        let config = PgConfig::builder()
            .user("app")
            .password("secret")
            .build()
            .expect("valid configuration");
        PgClient::connect_with(client_io, config)
            .await
            .expect("md5 authentication succeeds");
    };

    block_on(join(client, server));
}

#[test]
fn scram_authentication_performs_a_verified_exchange() {
    let password = "s3cret-password";
    let (client_io, server_io) = Duplex::pair();

    let server = async move {
        let mut server = FakeServer::new(server_io);
        server.read_startup().await;
        server.send(support::auth_sasl()).await;

        let (mechanism, client_first) = server.read_sasl_initial().await;
        assert_eq!(mechanism, "SCRAM-SHA-256");

        let mut scram = ScramServer::new(password);
        let server_first = scram.first(&client_first);
        server
            .send(support::auth_sasl_continue(server_first.as_bytes()))
            .await;

        let client_final = server.read_sasl_response().await;
        let server_final = scram.finish(&client_final);
        server
            .send_all(vec![
                support::auth_sasl_final(server_final.as_bytes()),
                support::auth_ok(),
                support::ready(b'I'),
            ])
            .await;
    };

    let client = async move {
        let config = PgConfig::builder()
            .user("app")
            .password(password)
            .build()
            .expect("valid configuration");
        PgClient::connect_with(client_io, config)
            .await
            .expect("SCRAM authentication succeeds");
    };

    block_on(join(client, server));
}

#[test]
fn extended_query_encodes_parameters_and_decodes_rows() {
    let sql = "SELECT id, name FROM users WHERE id = $1";
    let (client_io, server_io) = Duplex::pair();

    let server = async move {
        let mut server = FakeServer::new(server_io);
        server.read_startup().await;
        server.finish_trusted_startup().await;

        // First execution: `Parse` + `Describe(statement)` + `Sync`, so the
        // client learns the parameter types.
        let (tag, parse_payload) = server.read_frontend().await;
        assert_eq!(tag, b'P');
        assert_eq!(support::parse_parse(&parse_payload).query, sql);
        let (tag, describe_payload) = server.read_frontend().await;
        assert_eq!(tag, b'D');
        assert_eq!(describe_payload[0], b'S', "Describe targets the statement");
        let (tag, _) = server.read_frontend().await;
        assert_eq!(tag, b'S');
        server
            .send_all(vec![
                support::parse_complete(),
                support::parameter_description(&[oid(&Type::INT4)]),
                support::no_data(),
                support::ready(b'I'),
            ])
            .await;

        // Second execution: one round trip with explicit parameter types.
        let (parse, bind) = server.read_extended().await;
        assert_eq!(parse.query, sql);
        assert_eq!(parse.param_oids, vec![oid(&Type::INT4)]);
        assert_eq!(bind.formats, vec![1], "parameters are sent in binary");
        assert_eq!(
            bind.values,
            vec![Some(7i32.to_be_bytes().to_vec())],
            "the parameter is encoded as big-endian int4"
        );
        assert_eq!(bind.result_formats, vec![1], "rows are requested in binary");

        server
            .send_all(vec![
                support::parse_complete(),
                support::bind_complete(),
                support::row_description(&[
                    FakeColumn {
                        name: "id",
                        type_oid: oid(&Type::INT4),
                        type_size: 4,
                    },
                    FakeColumn {
                        name: "name",
                        type_oid: oid(&Type::TEXT),
                        type_size: -1,
                    },
                ]),
                support::data_row(&[Some(&42i32.to_be_bytes()[..]), Some(&b"bob"[..])]),
                support::command_complete("SELECT 1"),
                support::ready(b'I'),
            ])
            .await;
    };

    let client = async move {
        let config = PgConfig::builder().user("app").build().expect("valid");
        let mut client = PgClient::connect_with(client_io, config)
            .await
            .expect("startup succeeds");

        let result = client.query(sql, &[&7i32]).await.expect("query succeeds");
        assert_eq!(result.len(), 1);
        assert_eq!(result.command_tag(), Some("SELECT 1"));
        assert_eq!(result.affected_rows(), 1);

        let row = &result.rows()[0];
        assert_eq!(row.len(), 2);
        let column = row.column(0).expect("the row has a first column");
        assert_eq!(column.name(), "id");
        assert_eq!(column.type_(), &Type::INT4);
        let id: i32 = row.get(0).expect("int4 decodes");
        let name: String = row.get(1).expect("text decodes");
        assert_eq!((id, name), (42, "bob".to_owned()));
        assert!(!row.is_null(0));
    };

    block_on(join(client, server));
}

#[test]
fn server_errors_preserve_the_sqlstate() {
    let (client_io, server_io) = Duplex::pair();

    let server = async move {
        let mut server = FakeServer::new(server_io);
        server.read_startup().await;
        server.finish_trusted_startup().await;

        // The describe round trip fails with a missing relation.
        let (tag, _) = server.read_frontend().await;
        assert_eq!(tag, b'P');
        let (tag, _) = server.read_frontend().await;
        assert_eq!(tag, b'D');
        let (tag, _) = server.read_frontend().await;
        assert_eq!(tag, b'S');
        server
            .send_all(vec![
                error_response(&[
                    (b'S', "ERROR"),
                    (b'V', "ERROR"),
                    (b'C', "42P01"),
                    (b'M', "relation \"missing\" does not exist"),
                ]),
                support::ready(b'I'),
            ])
            .await;

        // The connection stays usable, so closing it must still be graceful.
        server.expect_terminate().await;
    };

    let client = async move {
        let config = PgConfig::builder().user("app").build().expect("valid");
        let mut client = PgClient::connect_with(client_io, config)
            .await
            .expect("startup succeeds");

        let error = client
            .query("SELECT * FROM missing", &[])
            .await
            .expect_err("the query must fail");
        match error {
            PgError::Db(error) => {
                assert_eq!(error.sqlstate, "42P01");
                assert_eq!(error.severity, "ERROR");
                assert!(error.message.contains("does not exist"));
                assert!(!error.is_unique_violation());
            }
            other => panic!("expected a database error, got {other}"),
        }
        assert!(client.is_usable(), "a server error is not fatal");

        client.close().await.expect("terminate succeeds");
    };

    block_on(join(client, server));
}

#[test]
fn transactions_are_rolled_back_before_reuse() {
    let (client_io, server_io) = Duplex::pair();

    let server = async move {
        let mut server = FakeServer::new(server_io);
        server.read_startup().await;
        server.finish_trusted_startup().await;

        // A simple statement: the command tag carries the affected row count.
        let sql = server.read_simple().await;
        assert_eq!(sql, "UPDATE counters SET value = 1");
        server
            .send_all(vec![
                support::command_complete("UPDATE 3"),
                support::ready(b'I'),
            ])
            .await;

        let sql = server.read_simple().await;
        assert_eq!(sql, "BEGIN");
        server
            .send_all(vec![
                support::command_complete("BEGIN"),
                support::ready(b'T'),
            ])
            .await;

        // The transaction guard is dropped, so the pool-side `reset` must roll
        // it back before the connection is reused.
        let sql = server.read_simple().await;
        assert_eq!(sql, "ROLLBACK");
        server
            .send_all(vec![
                support::command_complete("ROLLBACK"),
                support::ready(b'I'),
            ])
            .await;

        server.expect_terminate().await;
    };

    let client = async move {
        let config = PgConfig::builder().user("app").build().expect("valid");
        let mut client = PgClient::connect_with(client_io, config)
            .await
            .expect("startup succeeds");

        let affected = client
            .execute("UPDATE counters SET value = 1")
            .await
            .expect("statement succeeds");
        assert_eq!(affected, 3);

        {
            let transaction = client.begin().await.expect("BEGIN succeeds");
            drop(transaction);
        }
        assert_eq!(
            client.transaction_status(),
            TransactionStatus::InTransaction,
            "dropping the guard does not end the server-side transaction"
        );
        assert!(client.needs_reset(), "an abandoned transaction is dirty");

        client.reset().await.expect("reset succeeds");
        assert_eq!(client.transaction_status(), TransactionStatus::Idle);
        assert!(!client.needs_reset());

        client.close().await.expect("terminate succeeds");
    };

    block_on(join(client, server));
}

#[test]
fn an_unexpected_message_poisons_the_connection() {
    let (client_io, server_io) = Duplex::pair();

    let server = async move {
        let mut server = FakeServer::new(server_io);
        server.read_startup().await;
        server.finish_trusted_startup().await;
        // A BindComplete where the extended-query response should start is fine,
        // but a CloseComplete is not part of this conversation.
        let (tag, _) = server.read_frontend().await;
        assert_eq!(tag, b'P');
        let (tag, _) = server.read_frontend().await;
        assert_eq!(tag, b'D');
        let (tag, _) = server.read_frontend().await;
        assert_eq!(tag, b'S');
        server
            .send_all(vec![frame(b'3', &[]), support::ready(b'I')])
            .await;
        // The client closes the broken connection; the server just drops it.
    };

    let client = async move {
        let config = PgConfig::builder().user("app").build().expect("valid");
        let mut client = PgClient::connect_with(client_io, config)
            .await
            .expect("startup succeeds");
        let error = client.query("SELECT 1", &[]).await.expect_err("must fail");
        assert!(matches!(error, PgError::Protocol(_)), "got {error}");
        assert!(!client.is_usable(), "protocol errors poison the connection");
    };

    block_on(join(client, server));
}
