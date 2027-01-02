//! 日志门面（可观测性）。
//!
//! 设计依据：`docs/design/tracing.md`。本模块**始终编译**，是仓库内唯一的日志入口：
//!
//! - 启用 feature `tracing` 时，本模块把日志调用转发到 `tracing` crate 并正常记录事件；
//! - 未启用 feature 时，不启用本 crate 对 `tracing` 的直接依赖，所有入口都是**空操作**：
//!   不格式化、不产生事件，调用方无需 `#[cfg]` 或条件分支。
//!
//! 本模块提供两类入口：
//!
//! - 日志等级方法（[`trace`] / [`debug`] / [`info`] / [`warn`] / [`error`]）：用于普通文本日志；
//! - 结构化事件入口（[`pool`] / [`heartbeat`] / [`replica`] / [`transaction`] / [`sql`]）：
//!   按设计文档覆盖连接池、心跳、主从、事务与 SQL，字段与 target 集中定义在这里。
//!
//! 不要在业务代码中直接用 `tracing::info!` 等宏；统一调用本模块，才能保证关闭 feature 时
//! 空操作、开启 feature 时记录口径一致。
//!
//! # 覆盖范围
//!
//! | 子模块 | 设计文档要求记录的事件 |
//! | --- | --- |
//! | [`pool`] | acquire / release / create / close / timeout / exhausted |
//! | [`heartbeat`] | 探测开始 / 成功 / 失败 / 耗时 |
//! | [`replica`] | 选择主库 / 从库、切换、故障 |
//! | [`transaction`] | begin / commit / rollback / savepoint |
//! | [`sql`] | 开始 / 完成 / 失败 / 耗时 / 返回行数 |
//!
//! # 敏感信息
//!
//! - 不记录密码与任何连接凭据；调用方不得把凭据传给本模块。
//! - 不记录 SQL 参数值；SQL 文本按设计文档的草案记录，调用方必须保证文本中不含敏感字面量。
//! - 主从事件中的地址必须由调用方先脱敏（去掉用户名、密码与查询参数）。
//!
//! # target 与级别
//!
//! 结构化事件的 target 统一为 `ring_orm::<组件>`，具体常量见本模块的 `TARGET_*`；日志等级
//! 方法使用 [`TARGET_LOG`]。等级方法与同名的 `tracing` 级别一一对应。结构化事件的级别按
//! 草案约定：常规路径用 `DEBUG`（高频事件避免刷屏），失败与超时用 `WARN`，主从切换用
//! `INFO`。设计文档中级别、字段与 SQL 文本策略仍标为 ❓，后续调整不视为破坏性变更。
//!
//! # 示例
//!
//! ```
//! use std::time::Duration;
//!
//! use ring_orm_db::log::{self, pool, sql};
//!
//! log::info("started");
//! pool::acquire("primary", 7, Duration::from_millis(3), 4, 1);
//! sql::start("SELECT id FROM users WHERE id = $1", "SELECT");
//! sql::complete(
//!     "SELECT id FROM users WHERE id = $1",
//!     "SELECT",
//!     Duration::from_millis(2),
//!     1,
//! );
//! ```

// 关闭 feature 时所有参数都不会被使用；在门面内部集中豁免，避免每个入口重复标注。
#![cfg_attr(not(feature = "tracing"), allow(unused_variables))]

pub mod heartbeat;
pub mod pool;
pub mod replica;
pub mod sql;
pub mod transaction;

/// 日志等级方法使用的 `tracing` target。
pub const TARGET_LOG: &str = "ring_orm";

/// 连接池事件的 `tracing` target。
pub const TARGET_POOL: &str = "ring_orm::pool";

/// 心跳事件的 `tracing` target。
pub const TARGET_HEARTBEAT: &str = "ring_orm::heartbeat";

/// 主从事件的 `tracing` target。
pub const TARGET_REPLICA: &str = "ring_orm::replica";

/// 事务事件的 `tracing` target。
pub const TARGET_TRANSACTION: &str = "ring_orm::transaction";

/// SQL 事件的 `tracing` target。
pub const TARGET_SQL: &str = "ring_orm::sql";

/// 记录一条 `TRACE` 级别日志；feature `tracing` 关闭时为空操作。
///
/// `message` 仅在启用 feature 时格式化。
pub fn trace(message: impl std::fmt::Display) {
    #[cfg(feature = "tracing")]
    tracing::trace!(target: TARGET_LOG, "{message}");
}

/// 记录一条 `DEBUG` 级别日志；feature `tracing` 关闭时为空操作。
///
/// `message` 仅在启用 feature 时格式化。
pub fn debug(message: impl std::fmt::Display) {
    #[cfg(feature = "tracing")]
    tracing::debug!(target: TARGET_LOG, "{message}");
}

/// 记录一条 `INFO` 级别日志；feature `tracing` 关闭时为空操作。
///
/// `message` 仅在启用 feature 时格式化。
pub fn info(message: impl std::fmt::Display) {
    #[cfg(feature = "tracing")]
    tracing::info!(target: TARGET_LOG, "{message}");
}

/// 记录一条 `WARN` 级别日志；feature `tracing` 关闭时为空操作。
///
/// `message` 仅在启用 feature 时格式化。
pub fn warn(message: impl std::fmt::Display) {
    #[cfg(feature = "tracing")]
    tracing::warn!(target: TARGET_LOG, "{message}");
}

/// 记录一条 `ERROR` 级别日志；feature `tracing` 关闭时为空操作。
///
/// `message` 仅在启用 feature 时格式化。
pub fn error(message: impl std::fmt::Display) {
    #[cfg(feature = "tracing")]
    tracing::error!(target: TARGET_LOG, "{message}");
}

/// 把时长转为毫秒；超过 `u64::MAX` 时饱和，避免溢出与 panic。
///
/// 只在启用 `tracing` feature 时使用。
#[cfg(feature = "tracing")]
fn millis(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
