//! # ring-orm PostgreSQL 驱动
//!
//! 本 crate 只做两件事：**实现 `ring-orm-db` 定义的 trait**，以及**处理 PostgreSQL 线协议**。
//! 连接池、心跳、重试策略等横切能力全部在 `ring-orm-db` 中，驱动不重复实现。
//!
//! 目录是 `crates/postgresql`，包名是 `ring-orm-postgresql`（代码里写作 `ring_orm_postgresql`）。
//!
//! ## 当前状态
//!
//! 已实现手写、sans-io、零拷贝的 v3 协议层（[`proto`]）：后端消息解码、前端消息
//! 编码、增量分帧，以及全部单元/文档测试。连接状态机、认证流程、类型映射、方言与
//! 连接实现尚未开始；对外仍只重导出核心层的错误类型。
//!
//! ## 计划的模块划分
//!
//! | 模块 | 职责 |
//! | --- | --- |
//! | `proto` | ✅ 启动包、认证、简单查询/扩展查询、`ReadyForQuery` 等消息编解码 |
//! | `codec` | 基于完成式 IO 的读缓冲 + 帧状态机（半包/粘包处理） |
//! | `types` | SQL 类型 ↔ Rust 类型的双向映射，含 `NULL` 与 `Option<T>` 语义 |
//! | `dialect` | 占位符 `$1`、双引号标识符、`RETURNING`、分页语法 |
//! | `conn` | 核心层连接 trait 的 PostgreSQL 实现 |
//!
//! ## TLS
//!
//! 本 crate 不自行选择 TLS 后端，只转发 `ring-orm-db` 的互斥 feature：
//!
//! ```text
//! cargo build -p ring-orm-postgresql --features rustls
//! cargo build -p ring-orm-postgresql --features native-tls
//! ```
#![forbid(unsafe_code)]

pub mod proto;

pub use ring_orm_db::{Error, Result};
