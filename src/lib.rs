//! # ring-orm
//!
//! 构建在 [compio](https://docs.rs/compio) 运行时之上的异步 ORM：
//! thread-per-core、完成式 IO（io_uring / IOCP），连接与连接池绑定在创建它的线程上。
//!
//! ## 分层
//!
//! ```text
//! ring-orm (本 crate：门面，重导出 + feature 聚合)
//!   ├── ring-orm-db          核心层：连接池、心跳、方言与错误（驱动无关）
//!   └── ring-orm-postgresql  PostgreSQL 驱动（feature = "postgresql"）
//!   └── ring-orm-mysql       MySQL 驱动（feature = "mysql"）
//!   └── ring-orm-sqlite      SQLite 驱动（feature = "sqlite"）
//! ```
//!
//! 调用方通常只需要本 crate；需要更细粒度控制时可以直接依赖 `ring-orm-db` 或具体驱动。
//!
//! ## 当前状态
//!
//! PostgreSQL 与 MySQL 的手写、sans-io、零拷贝协议层已落地，SQLite 的数据库
//! 文件格式解析层已落地；连接、连接池、类型映射与 ORM 体系尚未实现。
//!
//! ## 开启驱动
//!
//! 门面**不默认启用任何驱动**，需要显式开启：
//!
//! ```text
//! cargo add ring-orm --features postgresql
//! cargo add ring-orm --features mysql
//! cargo add ring-orm --features sqlite
//! ```
//!
//! ## TLS
//!
//! TLS 后端由 `ring-orm-db` 统一收口，`native-tls` 与 `rustls` 互斥（同时启用会编译失败），
//! 且默认都不开启——纯文本连接（本地开发、unix socket、内网）无需 TLS：
//!
//! ```text
//! cargo add ring-orm --features postgresql,rustls       # 推荐：纯 Rust 实现
//! cargo add ring-orm --features postgresql,native-tls   # 依赖系统 TLS 库
//! ```
//!
//! ## 日志
//!
//! 日志 / 可观测性通过 [`log`] 门面调用：`tracing` feature 开启时转发到 `tracing` 并正常记录；
//! 关闭时（默认）所有入口都为空操作，调用方无需条件编译。日志能力由 `ring-orm-db` 的 feature
//! 统一收口：
//!
//! ```text
//! cargo add ring-orm --features tracing
//! ```
//!
//! ## 线程模型
//!
//! 本库**不创建运行时**，也不假定任何 `Send + Sync` 约束。调用方负责建立
//! `compio::runtime::Runtime`，并在**同一个线程**上创建与使用连接池。
//!
//! ```text
//! fn main() -> std::io::Result<()> {
//!     compio::runtime::Runtime::new()?.block_on(async {
//!         // 连接池在此线程创建与使用
//!         Ok(())
//!     })
//! }
//! ```
#![forbid(unsafe_code)]

pub use ring_orm_db::{Error, Result};

/// 日志门面（`tracing` 的包装）：feature `tracing` 开启时转发到 `tracing`，关闭时为空操作。
pub use ring_orm_db::log;

/// PostgreSQL 驱动（包名 `ring-orm-postgresql`，目录 `crates/postgresql`）。
#[cfg(feature = "postgresql")]
pub use ::ring_orm_postgresql as postgresql;

/// MySQL 驱动（包名 `ring-orm-mysql`，目录 `crates/mysql`）。
#[cfg(feature = "mysql")]
pub use ::ring_orm_mysql as mysql;

/// SQLite 驱动（包名 `ring-orm-sqlite`，目录 `crates/sqlite`）。
#[cfg(feature = "sqlite")]
pub use ::ring_orm_sqlite as sqlite;
