//! 事务事件：begin / commit / rollback / savepoint。
//!
//! 是否支持 savepoint 仍待设计确认；入口先按设计文档的事件表保留。
//! feature `tracing` 关闭时这里的入口全部为空操作。

use std::time::Duration;

/// 事务开始。
pub fn begin(tx_id: u64) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_TRANSACTION,
        tracing::Level::DEBUG,
        tx_id,
        state = "begin",
        "事务开始"
    );
}

/// 事务提交成功。
///
/// `elapsed` 是从开始到提交的耗时。
pub fn commit(tx_id: u64, elapsed: Duration) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_TRANSACTION,
        tracing::Level::DEBUG,
        tx_id,
        state = "commit",
        elapsed_ms = super::millis(elapsed),
        "事务提交"
    );
}

/// 事务回滚完成。
///
/// `elapsed` 是从开始到回滚的耗时。
pub fn rollback(tx_id: u64, elapsed: Duration) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_TRANSACTION,
        tracing::Level::DEBUG,
        tx_id,
        state = "rollback",
        elapsed_ms = super::millis(elapsed),
        "事务回滚"
    );
}

/// 在事务内设置保存点 `name`。
pub fn savepoint(tx_id: u64, name: &str) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_TRANSACTION,
        tracing::Level::DEBUG,
        tx_id,
        state = "savepoint",
        savepoint = name,
        "设置保存点"
    );
}
