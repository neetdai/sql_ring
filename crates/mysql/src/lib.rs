//! # ring-orm MySQL 驱动
//!
//! 本 crate 只做两件事：**实现 `ring-orm-db` 定义的 trait**，以及**处理 MySQL 线协议**。
//! 连接池、心跳、重试策略等横切能力全部在 `ring-orm-db` 中，驱动不重复实现。
//!
//! 目录是 `crates/mysql`，包名是 `ring-orm-mysql`（代码里写作 `ring_orm_mysql`）。
//!
//! ## 当前状态
//!
//! 已实现手写、sans-io、零拷贝的 MySQL 协议层（[`proto`]）：包分帧、握手包、
//! 认证消息、命令编码、OK/ERR/EOF 响应、列定义、文本行与二进制行解码，以及对应的
//! 单元/文档测试。连接状态机、认证算法、类型映射、方言与连接实现尚未开始；对外仍
//! 只重导出核心层的错误类型。
//!
//! ## 计划的模块划分
//!
//! | 模块 | 职责 |
//! | --- | --- |
//! | `proto` | ✅ 包分帧、握手、认证消息、命令与结果集消息的 sans-io 编解码 |
//! | `codec` | 基于完成式 IO 的读缓冲 + 包状态机（半包/粘包处理） |
//! | `types` | SQL 类型 ↔ Rust 类型的双向映射，含 `NULL` 与 `Option<T>` 语义 |
//! | `dialect` | 占位符 `?`、反引号标识符、分页语法与类型名 |
//! | `conn` | 核心层连接 trait 的 MySQL 实现 |
//!
//! ## TLS
//!
//! 本 crate 不自行选择 TLS 后端，只转发 `ring-orm-db` 的互斥 feature：
//!
//! ```text
//! cargo build -p ring-orm-mysql --features rustls
//! cargo build -p ring-orm-mysql --features native-tls
//! ```
//!
//! 协议层已经提供 `encode_ssl_request` 与 `encode_handshake_response`，但 TLS 升级本身
//! 属于后续的连接/IO 层。
#![forbid(unsafe_code)]

pub mod proto;

pub use ring_orm_db::{Error, Result};
