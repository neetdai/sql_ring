//! 错误类型：全仓库**唯一**的库级错误枚举。
//!
//! 设计原则：
//!
//! 1. **单一枚举**——驱动、连接池、查询层都返回 [`Error`]，不各自另立炉灶。
//! 2. **按调用方能否决策来划分变体**——能重试的（超时、池耗尽）、能修正的（配置、SQL）、
//!    不该重试的（协议错误、类型不匹配）必须可区分。
//! 3. **保留错误链**——底层 `io::Error` 用 `#[from]` 挂在 [`Error::Io`] 上，不做 `to_string()` 压平。
//! 4. **可扩张**——枚举标 `#[non_exhaustive]`，新增变体不构成破坏性变更。
//!
//! # 示例
//!
//! ```
//! use ring_orm_db::Error;
//!
//! let err = Error::TypeMismatch {
//!     expected: "int4",
//!     actual: "text",
//! };
//! assert!(err.to_string().contains("int4"));
//! ```
use std::result::Result as StdResult;

/// ring-orm 的统一错误类型。
///
/// 每个变体对应调用方能做出**不同决策**的一类失败；如果两个变体的处置方式完全一样，
/// 它们就应该合并。
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// 底层 IO 失败：建连、读写、超时后的套接字错误都落在这里。
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),

    /// 连接配置无效：URL 无法解析、必填项缺失、参数取值越界。
    #[error("配置无效: {0}")]
    Config(String),

    /// 线协议被破坏：长度非法、帧类型未知、握手状态机走到不可能的分支。
    ///
    /// 这类错误**不可重试**，连接必须丢弃。
    #[error("协议错误: {0}")]
    Protocol(String),

    /// 数据库返回的值无法映射到调用方声明的 Rust 类型。
    #[error("类型不匹配: 期望 {expected}，实际 {actual}")]
    TypeMismatch {
        /// 调用方声明（映射目标）的类型名。
        expected: &'static str,
        /// 数据库实际给出的类型名。
        actual: &'static str,
    },

    /// 行解码失败：缺少必需列、列类型无法由 serde 表示，或自定义校验拒绝该行。
    #[error("行解码失败: {0}")]
    Decode(String),

    /// 数据库返回了业务错误（SQL 语法、约束冲突、权限不足等）。
    #[error("数据库错误 (code={code:?}): {message}")]
    Database {
        /// 数据库侧的稳定错误码（PostgreSQL 为 SQLSTATE）。
        code: Option<String>,
        /// 数据库给出的可读信息。
        message: String,
    },

    /// 操作超时：`stage` 标识卡在哪一步（建连 / 查询 / 池获取 / 心跳）。
    #[error("操作超时: {stage}")]
    Timeout {
        /// 超时发生的阶段名，用于日志与告警定位。
        stage: &'static str,
    },

    /// 连接池已达 `max_size` 且等待超出 `acquire_timeout`。
    #[error("连接池已耗尽（等待 {waited_ms} ms）")]
    PoolExhausted {
        /// 实际等待时长，便于判断是"池太小"还是"查询太慢"。
        waited_ms: u64,
    },

    /// 连接池已关闭，不再接受任何借用请求。
    #[error("连接池已关闭")]
    PoolClosed,

    /// 要求至少一行，但查询没有返回任何行。
    ///
    /// 由 `fetch_one` 一类接口使用；与数据库返回的业务错误不同，这是调用方对行数的
    /// 预期未被满足。
    #[error("查询没有返回任何行")]
    NotFound,
}

/// 本 crate 及整个仓库常用的结果别名。
pub type Result<T, E = Error> = StdResult<T, E>;

impl serde::de::Error for Error {
    fn custom<T: std::fmt::Display>(msg: T) -> Self {
        Self::Decode(msg.to_string())
    }
}
