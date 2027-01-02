//! 日志门面集成测试。
//!
//! - 默认（feature 关闭）下验证所有入口都可调用且为空操作，不会因缺少 `tracing` 而编译失败；
//! - `--features tracing` 下用自定义 `Subscriber` 验证等级、target 与结构化字段。

#[cfg(not(feature = "tracing"))]
use std::time::Duration;

#[cfg(not(feature = "tracing"))]
use ring_orm_db::log::{self, heartbeat, pool, replica, sql, transaction};

#[cfg(not(feature = "tracing"))]
#[test]
fn log_facade_is_callable_without_feature() {
    log::trace("trace");
    log::debug("debug");
    log::info("info");
    log::warn("warn");
    log::error("error");
    log::info(format!("formatted {}", 1));

    pool::acquire("primary", 7, Duration::from_millis(3), 4, 1);
    pool::release("primary", 7, 4, 1);
    pool::create("primary", 8, 5, 1);
    pool::close("primary", 7, "idle timeout", 3, 0);
    pool::exhausted("primary", 10, 0, 10);
    pool::timeout("primary", Duration::from_secs(5), 0, 10);
    pool::create_failed("primary", &std::io::Error::other("boom"), 0, 10);

    heartbeat::start(5);
    heartbeat::success(5, Duration::from_millis(1));
    heartbeat::failure(
        5,
        Duration::from_millis(1),
        &std::io::Error::other("timeout"),
    );

    replica::selected(replica::Role::Primary, "primary.internal:5432", "policy");
    replica::switched(
        replica::Role::Primary,
        replica::Role::Replica,
        "replica.internal:5432",
        "failover",
    );
    replica::failed(
        replica::Role::Replica,
        "replica.internal:5432",
        &std::io::Error::other("down"),
    );

    transaction::begin(1);
    transaction::commit(1, Duration::from_millis(2));
    transaction::rollback(2, Duration::from_millis(2));
    transaction::savepoint(1, "sp1");

    sql::start("SELECT 1", "SELECT");
    sql::complete("SELECT 1", "SELECT", Duration::from_millis(1), 1);
    sql::fail(
        "SELECT 1",
        "SELECT",
        Duration::from_millis(1),
        &std::io::Error::other("err"),
    );
}

#[cfg(feature = "tracing")]
mod enabled {
    use std::fmt;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use ring_orm_db::log::{
        self, TARGET_HEARTBEAT, TARGET_LOG, TARGET_POOL, TARGET_REPLICA, TARGET_SQL,
        TARGET_TRANSACTION, heartbeat, pool, replica, sql, transaction,
    };
    use tracing::field::{Field, Visit};
    use tracing::span;
    use tracing::subscriber::Subscriber;
    use tracing::{Event, Level, Metadata};

    #[derive(Debug, PartialEq)]
    struct CapturedEvent {
        target: String,
        level: Level,
        message: String,
        fields: Vec<(String, String)>,
    }

    impl CapturedEvent {
        fn field(&self, name: &str) -> Option<&str> {
            self.fields
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.as_str())
        }
    }

    #[derive(Default)]
    struct FieldVisitor {
        message: Option<String>,
        fields: Vec<(String, String)>,
    }

    impl FieldVisitor {
        fn record(&mut self, field: &Field, value: String) {
            if field.name() == "message" {
                self.message = Some(value);
            } else {
                self.fields.push((field.name().to_owned(), value));
            }
        }
    }

    impl Visit for FieldVisitor {
        fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
            self.record(field, format!("{value:?}"));
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            self.record(field, value.to_owned());
        }

        fn record_u64(&mut self, field: &Field, value: u64) {
            self.record(field, value.to_string());
        }

        fn record_i64(&mut self, field: &Field, value: i64) {
            self.record(field, value.to_string());
        }

        fn record_bool(&mut self, field: &Field, value: bool) {
            self.record(field, value.to_string());
        }
    }

    struct Recorder {
        events: Arc<Mutex<Vec<CapturedEvent>>>,
    }

    impl Subscriber for Recorder {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }

        fn record(&self, _span: &span::Id, _values: &span::Record<'_>) {}

        fn record_follows_from(&self, _span: &span::Id, _follows: &span::Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut visitor = FieldVisitor::default();
            event.record(&mut visitor);
            let captured = CapturedEvent {
                target: event.metadata().target().to_owned(),
                level: *event.metadata().level(),
                message: visitor.message.unwrap_or_default(),
                fields: visitor.fields,
            };
            if let Ok(mut events) = self.events.lock() {
                events.push(captured);
            }
        }

        fn enter(&self, _span: &span::Id) {}

        fn exit(&self, _span: &span::Id) {}
    }

    fn capture(run: impl FnOnce()) -> Vec<CapturedEvent> {
        let events = Arc::new(Mutex::new(Vec::new()));
        let subscriber = Recorder {
            events: Arc::clone(&events),
        };
        tracing::subscriber::with_default(subscriber, run);
        let mut guard = events.lock().unwrap();
        std::mem::take(&mut *guard)
    }

    fn error(message: &str) -> std::io::Error {
        std::io::Error::other(message)
    }

    #[test]
    fn level_methods_record_with_matching_levels() {
        let events = capture(|| {
            log::trace("trace message");
            log::debug("debug message");
            log::info("info message");
            log::warn("warn message");
            log::error("error message");
        });

        let expected = [
            (Level::TRACE, "trace message"),
            (Level::DEBUG, "debug message"),
            (Level::INFO, "info message"),
            (Level::WARN, "warn message"),
            (Level::ERROR, "error message"),
        ];
        assert_eq!(events.len(), expected.len());
        for (event, (level, message)) in events.iter().zip(expected) {
            assert_eq!(event.target, TARGET_LOG);
            assert_eq!(event.level, level);
            assert_eq!(event.message, message);
        }
    }

    #[test]
    fn pool_events_carry_context() {
        let events = capture(|| {
            pool::acquire("primary", 7, Duration::from_millis(12), 3, 2);
            pool::release("primary", 7, 4, 1);
            pool::create("primary", 8, 5, 1);
            pool::close("primary", 7, "idle timeout", 3, 0);
            pool::exhausted("primary", 10, 0, 10);
            pool::timeout("primary", Duration::from_secs(5), 0, 10);
            pool::create_failed("primary", &error("boom"), 0, 10);
        });

        assert_eq!(events.len(), 7);
        for event in &events {
            assert_eq!(event.target, TARGET_POOL);
            assert_eq!(event.field("pool_id"), Some("primary"));
        }

        assert_eq!(events[0].level, Level::DEBUG);
        assert_eq!(events[0].message, "连接池获取连接");
        assert_eq!(events[0].field("connection_id"), Some("7"));
        assert_eq!(events[0].field("waited_ms"), Some("12"));
        assert_eq!(events[0].field("idle"), Some("3"));
        assert_eq!(events[0].field("in_use"), Some("2"));

        assert_eq!(events[1].field("connection_id"), Some("7"));
        assert_eq!(events[1].field("idle"), Some("4"));
        assert_eq!(events[1].field("in_use"), Some("1"));

        assert_eq!(events[2].field("connection_id"), Some("8"));
        assert_eq!(events[3].field("reason"), Some("idle timeout"));
        assert_eq!(events[4].field("max_usable"), Some("10"));

        assert_eq!(events[5].level, Level::WARN);
        assert_eq!(events[5].field("waited_ms"), Some("5000"));

        assert_eq!(events[6].level, Level::WARN);
        assert_eq!(events[6].field("error"), Some("boom"));
    }

    #[test]
    fn heartbeat_events_carry_timing_and_failure() {
        let events = capture(|| {
            heartbeat::start(5);
            heartbeat::success(5, Duration::from_millis(1500));
            heartbeat::failure(5, Duration::from_millis(250), &error("timeout"));
        });

        assert_eq!(events.len(), 3);
        for event in &events {
            assert_eq!(event.target, TARGET_HEARTBEAT);
            assert_eq!(event.field("connection_id"), Some("5"));
        }

        assert_eq!(events[0].level, Level::DEBUG);
        assert_eq!(events[1].field("elapsed_ms"), Some("1500"));

        assert_eq!(events[2].level, Level::WARN);
        assert_eq!(events[2].field("elapsed_ms"), Some("250"));
        assert_eq!(events[2].field("error"), Some("timeout"));
    }

    #[test]
    fn replica_events_record_role_and_address() {
        assert_eq!(replica::Role::Primary.to_string(), "primary");
        assert_eq!(replica::Role::Replica.as_str(), "replica");

        let events = capture(|| {
            replica::selected(
                replica::Role::Replica,
                "replica1.internal:5432",
                "read policy",
            );
            replica::switched(
                replica::Role::Replica,
                replica::Role::Primary,
                "primary.internal:5432",
                "replica down",
            );
            replica::failed(
                replica::Role::Primary,
                "primary.internal:5432",
                &error("connection refused"),
            );
        });

        assert_eq!(events.len(), 3);
        for event in &events {
            assert_eq!(event.target, TARGET_REPLICA);
        }

        assert_eq!(events[0].level, Level::DEBUG);
        assert_eq!(events[0].field("role"), Some("replica"));
        assert_eq!(events[0].field("addr"), Some("replica1.internal:5432"));
        assert_eq!(events[0].field("reason"), Some("read policy"));

        assert_eq!(events[1].level, Level::INFO);
        assert_eq!(events[1].field("from_role"), Some("replica"));
        assert_eq!(events[1].field("to_role"), Some("primary"));
        assert_eq!(events[1].field("addr"), Some("primary.internal:5432"));

        assert_eq!(events[2].level, Level::WARN);
        assert_eq!(events[2].field("role"), Some("primary"));
        assert_eq!(events[2].field("error"), Some("connection refused"));
    }

    #[test]
    fn transaction_events_record_state_and_timing() {
        let events = capture(|| {
            transaction::begin(42);
            transaction::commit(42, Duration::from_millis(7));
            transaction::rollback(43, Duration::from_millis(9));
            transaction::savepoint(42, "sp1");
        });

        assert_eq!(events.len(), 4);
        assert_eq!(events[0].target, TARGET_TRANSACTION);
        assert_eq!(events[0].field("tx_id"), Some("42"));
        assert_eq!(events[0].field("state"), Some("begin"));

        assert_eq!(events[1].field("state"), Some("commit"));
        assert_eq!(events[1].field("elapsed_ms"), Some("7"));

        assert_eq!(events[2].field("tx_id"), Some("43"));
        assert_eq!(events[2].field("state"), Some("rollback"));
        assert_eq!(events[2].field("elapsed_ms"), Some("9"));

        assert_eq!(events[3].field("state"), Some("savepoint"));
        assert_eq!(events[3].field("savepoint"), Some("sp1"));
    }

    #[test]
    fn sql_events_record_statement_context() {
        const SELECT: &str = "SELECT id FROM users WHERE id = $1";
        const INSERT: &str = "INSERT INTO users (name) VALUES ($1)";

        let events = capture(|| {
            sql::start(SELECT, "SELECT");
            sql::complete(SELECT, "SELECT", Duration::from_millis(3), 1);
            sql::fail(
                INSERT,
                "INSERT",
                Duration::from_millis(4),
                &error("constraint"),
            );
        });

        assert_eq!(events.len(), 3);
        for event in &events {
            assert_eq!(event.target, TARGET_SQL);
        }

        assert_eq!(events[0].level, Level::DEBUG);
        assert_eq!(events[0].field("sql"), Some(SELECT));
        assert_eq!(events[0].field("statement_type"), Some("SELECT"));

        assert_eq!(events[1].level, Level::DEBUG);
        assert_eq!(events[1].field("elapsed_ms"), Some("3"));
        assert_eq!(events[1].field("rows"), Some("1"));

        assert_eq!(events[2].level, Level::WARN);
        assert_eq!(events[2].field("sql"), Some(INSERT));
        assert_eq!(events[2].field("statement_type"), Some("INSERT"));
        assert_eq!(events[2].field("elapsed_ms"), Some("4"));
        assert_eq!(events[2].field("error"), Some("constraint"));
    }

    #[test]
    fn elapsed_millis_saturates_instead_of_overflowing() {
        let events = capture(|| {
            sql::complete("SELECT 1", "SELECT", Duration::MAX, 0);
        });
        assert_eq!(
            events[0].field("elapsed_ms"),
            Some(u64::MAX.to_string().as_str())
        );
    }
}
