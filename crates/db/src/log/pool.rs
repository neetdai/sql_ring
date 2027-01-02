//! 连接池事件：acquire / release / create / close / timeout / exhausted。
//!
//! 字段含义见 [`crate::log`] 的设计说明；连接 id、空闲数、使用中数量由连接池在事件
//! 发生的位置提供。feature `tracing` 关闭时这里的入口全部为空操作。

use std::time::Duration;

/// 已从池中取得一条连接（复用空闲连接，或新建常驻 / 临时连接）。
///
/// `waited` 是从发起获取到成功取得连接的等待耗时；`idle`、`in_use` 是取得后的统计。
pub fn acquire(pool_id: &str, connection_id: u64, waited: Duration, idle: usize, in_use: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_POOL,
        tracing::Level::DEBUG,
        pool_id,
        connection_id,
        waited_ms = super::millis(waited),
        idle,
        in_use,
        "连接池获取连接"
    );
}

/// 连接已归还到池中或转为常驻连接。
///
/// `idle`、`in_use` 是归还后的统计。
pub fn release(pool_id: &str, connection_id: u64, idle: usize, in_use: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_POOL,
        tracing::Level::DEBUG,
        pool_id,
        connection_id,
        idle,
        in_use,
        "连接池归还连接"
    );
}

/// 池新建了一条连接（启动补齐、扩容或临时连接）。
///
/// `idle`、`in_use` 是新建后的统计。
pub fn create(pool_id: &str, connection_id: u64, idle: usize, in_use: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_POOL,
        tracing::Level::DEBUG,
        pool_id,
        connection_id,
        idle,
        in_use,
        "连接池新建连接"
    );
}

/// 池关闭并丢弃了一条连接。
///
/// `reason` 说明关闭原因（寿命到期、空闲超时、健康检查失败、归还时已损坏等）。
pub fn close(pool_id: &str, connection_id: u64, reason: &str, idle: usize, in_use: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_POOL,
        tracing::Level::DEBUG,
        pool_id,
        connection_id,
        reason,
        idle,
        in_use,
        "连接池关闭连接"
    );
}

/// 获取连接排队超时，调用方将收到池耗尽错误。
///
/// `waited` 是实际排队等待时长；`idle`、`in_use` 是超时时的统计。
pub fn timeout(pool_id: &str, waited: Duration, idle: usize, in_use: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_POOL,
        tracing::Level::WARN,
        pool_id,
        waited_ms = super::millis(waited),
        idle,
        in_use,
        "连接池等待连接超时"
    );
}

/// 池已达到最大可使用数量且无空闲连接，获取方开始排队等待。
///
/// `max_usable` 是池的最大可使用数量；`idle`、`in_use` 是排队前的统计。
pub fn exhausted(pool_id: &str, max_usable: usize, idle: usize, in_use: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_POOL,
        tracing::Level::DEBUG,
        pool_id,
        max_usable,
        idle,
        in_use,
        "连接池已达最大可用连接数，开始排队"
    );
}

/// 新建连接失败（启动补齐最小常驻数量、扩容、临时连接或心跳补足）。
///
/// `error` 是失败原因；`idle`、`in_use` 是失败时的统计。
pub fn create_failed(pool_id: &str, error: &dyn std::error::Error, idle: usize, in_use: usize) {
    #[cfg(feature = "tracing")]
    tracing::event!(
        target: super::TARGET_POOL,
        tracing::Level::WARN,
        pool_id,
        error = %error,
        idle,
        in_use,
        "连接池新建连接失败"
    );
}
