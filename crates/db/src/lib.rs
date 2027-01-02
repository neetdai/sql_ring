//! # ring-orm 核心层（`ring-orm-db`）
//!
//! 本 crate 持有**与具体数据库无关**的一切：连接状态机、连接池、心跳调度、行/值/类型的抽象，
//! 以及所有驱动都要实现的 trait。驱动的职责只有两件事——实现这些 trait、处理自家线协议。
//!
//! ## 在本仓库中的位置
//!
//! ```text
//! ring-orm (门面) ──> ring-orm-db (本 crate) <── ring-orm-postgresql / ring-orm-mysql / ring-orm-sqlite
//! ```
//!
//! 目录是 `crates/db`，包名是 `ring-orm-db`（代码里写作 `ring_orm_db`）。
//!
//! 依赖方向是单向的：**本 crate 永远不认识任何具体数据库**。
//! 一旦这里出现 `Postgres`、`MySql`、`Sqlite` 这类词，抽象就已经漏了，
//! 应改为在 `dialect` 里加一个方法，并在驱动侧实现。
//!
//! ## 当前状态
//!
//! 脚手架阶段：错误类型、核心 trait、行视图 / serde 解码与结果流已定义，连接池与连接实现尚未实现。
//! 影响可扩展性的公开枚举（如 [`Error`] / [`ValueRef`]）标注了 `#[non_exhaustive]`。
//!
//! ## TLS 后端
//!
//! TLS 能力由 **本 crate 的 feature 统一收口**，驱动与门面只做转发，不允许各自另开门路。
//! `native-tls` 与 `rustls` **互斥**：同时启用会在编译期报错。两者默认都**不**开启。
//!
//! ```text
//! cargo build -p ring-orm-db --features rustls          # 推荐：纯 Rust 实现，无系统库依赖
//! cargo build -p ring-orm-db --features native-tls      # 依赖系统 OpenSSL/SChannel/SecureTransport
//! cargo build -p ring-orm-db                            # 不启用任何 TLS 后端
//! ```
//!
//! ## 日志门面（可选 feature `tracing`）
//!
//! [`log`] 模块**始终编译**，是仓库内唯一的日志入口：feature `tracing` 开启时把调用转发到
//! `tracing` 正常记录；关闭时不启用本 crate 对 `tracing` 的直接依赖，所有日志入口都是空操作，
//! 调用方无需 `#[cfg]` 或条件分支。日志能力由本 crate 的 feature 统一收口，驱动与门面只转发
//! 同名 feature。
//!
//! ```text
//! cargo build -p ring-orm-db --features tracing
//! cargo test -p ring-orm-db --features tracing
//! ```
//!
//! ## 红线
//!
//! 本 crate 及本仓库全部 crate 均 `#![forbid(unsafe_code)]`，库路径不允许 `panic!`/`unwrap`。
//!
//! # 示例
//!
//! ```
//! use ring_orm_db::{Error, Result};
//!
//! fn guard(ready: bool) -> Result<()> {
//!     if ready { Ok(()) } else { Err(Error::PoolClosed) }
//! }
//!
//! assert!(guard(true).is_ok());
//! assert!(matches!(guard(false), Err(Error::PoolClosed)));
//! ```
#![forbid(unsafe_code)]

pub mod error;
pub mod log;
pub mod row;
pub mod stream;
pub mod traits;

pub use error::{Error, Result};
pub use row::{Deserialize, DeserializeOwned, RowView, ValueRef};
pub use stream::{CollectRows, FetchStream, RowCursor};
pub use traits::{Connection, Driver, Executor, Transaction};

// TLS 后端必须唯一：两者同开会让构建膨胀，且"实际生效的是哪个"不可预期。
// 这里用编译期错误把问题挡在构建阶段，而不是留到运行期才发现 TLS 没生效。
#[cfg(all(feature = "native-tls", feature = "rustls"))]
compile_error!(
    "ring-orm: TLS 后端只能启用一个，当前同时启用了 `native-tls` 与 `rustls`。\n\
     请改用 `--features rustls`（推荐）或 `--features native-tls`，\n\
     并注意 `--all-features` 会同时打开两者，不能用于本仓库的校验命令。"
);
