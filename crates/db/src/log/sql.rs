//! SQL 事件：开始 / 完成 / 失败 / 耗时 / 返回行数。
//!
//! 本模块**不接收参数值**；`sql` 是 SQL 文本，调用方必须保证其中不含内联的敏感字面量。
//! feature `tracing` 关闭时这里的入口全部为空操作。

use std::time::Duration;

/// SQL 开始执行。
///
/// `statement_type` 是语句类型标签（如 `SELECT`），由调用方给出。
pub fn start(sql: &str, statement_type: &str) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_SQL,
        tracing::Level::DEBUG,
        sql,
        statement_type,
        "SQL 开始执行"
    );
}

/// SQL 执行完成。
///
/// `elapsed` 是执行耗时；`rows` 是返回 / 影响的行数。
pub fn complete(sql: &str, statement_type: &str, elapsed: Duration, rows: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_SQL,
        tracing::Level::DEBUG,
        sql,
        statement_type,
        elapsed_ms = super::millis(elapsed),
        rows,
        "SQL 执行完成"
    );
}

/// SQL 执行失败。
///
/// `elapsed` 是失败前的执行耗时；`error` 是失败原因。
pub fn fail(sql: &str, statement_type: &str, elapsed: Duration, error: &dyn std::error::Error) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_SQL,
        tracing::Level::WARN,
        sql,
        statement_type,
        elapsed_ms = super::millis(elapsed),
        error = %error,
        "SQL 执行失败"
    );
}
