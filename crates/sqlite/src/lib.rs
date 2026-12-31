//! # ring-orm SQLite 驱动
//!
//! 本 crate 只做两件事：**实现 `ring-orm-db` 定义的 trait**，以及**处理 SQLite
//! 的存储层格式**。连接池、心跳、重试策略等横切能力全部在 `ring-orm-db` 中，
//! 驱动不重复实现。
//!
//! 目录是 `crates/sqlite`，包名是 `ring-orm-sqlite`（代码里写作 `ring_orm_sqlite`）。
//!
//! ## 当前状态
//!
//! 已实现手写、sans-io、零拷贝的 SQLite 数据库文件格式解析层（[`proto`]）：
//! 100 字节数据库头、变长整数、B-tree 页头与单元、记录格式（serial type）、
//! 溢出页链的单页解码，以及对应的单元/文档测试。纯 Rust 执行引擎、VFS、
//! 连接状态机、类型映射、方言与连接实现尚未开始；对外仍只重导出核心层的错误类型。
//!
//! ## 计划的模块划分
//!
//! | 模块 | 职责 |
//! | --- | --- |
//! | `proto` | ✅ 数据库文件格式的 sans-io 解析（页、B-tree 单元、记录、溢出页） |
//! | `engine` | 纯 Rust SQL 引擎（词法/语法、执行计划、B-tree 遍历） |
//! | `vfs` | 文件/内存数据库的同步存储抽象 |
//! | `types` | SQLite 存储类 ↔ Rust 类型的映射，含 `NULL` 与 `Option<T>` 语义 |
//! | `dialect` | 占位符 `:name`/`?`、标识符引用、分页语法与类型名 |
//! | `conn` | 核心层连接 trait 的 SQLite 实现 |
//!
//! SQLite 是本地引擎，不需要认证、TLS 或字节流连接；它的「协议层」就是磁盘上的
//! 数据库文件格式。协议解析层不持有文件、不创建线程、不依赖 compio，IO 与同步
//! 执行适配留给后续的 `vfs`/`conn` 模块。
//!
//! ## TLS
//!
//! SQLite 本身不使用 TLS；本 crate 仍转发与其它驱动同名的 feature，保证门面可以
//! 统一开启或关闭 TLS 后端：
//!
//! ```text
//! cargo build -p ring-orm-sqlite --features rustls
//! cargo build -p ring-orm-sqlite --features native-tls
//! ```
#![forbid(unsafe_code)]

pub mod proto;

pub use ring_orm_db::{Error, Result};
