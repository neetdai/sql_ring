//! 心跳事件：探测开始 / 成功 / 失败 / 耗时。
//!
//! 心跳由连接池的定时任务与借用前校验触发，二者共用这里的入口。
//! feature `tracing` 关闭时这里的入口全部为空操作。

use std::time::Duration;

/// 对一条空闲连接开始健康探测。
pub fn start(connection_id: u64) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_HEARTBEAT,
        tracing::Level::DEBUG,
        connection_id,
        "心跳探测开始"
    );
}

/// 健康探测成功，连接可以继续使用。
///
/// `elapsed` 是本次探测耗时。
pub fn success(connection_id: u64, elapsed: Duration) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_HEARTBEAT,
        tracing::Level::DEBUG,
        connection_id,
        elapsed_ms = super::millis(elapsed),
        "心跳探测成功"
    );
}

/// 健康探测失败，连接应被剔除并关闭。
///
/// `elapsed` 是本次探测耗时；`error` 是失败原因。
pub fn failure(connection_id: u64, elapsed: Duration, error: &dyn std::error::Error) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_HEARTBEAT,
        tracing::Level::WARN,
        connection_id,
        elapsed_ms = super::millis(elapsed),
        error = %error,
        "心跳探测失败"
    );
}
