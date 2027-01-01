//! 驱动无关的核心 trait。
//!
//! 本模块定义驱动必须实现的最小接口：
//!
//! - [`Driver`]：驱动 / 方言类型，负责关联连接、配置、语句与行类型，并建立连接；
//! - [`Connection`]：单条连接的**生命周期**能力与闭包式事务入口；
//! - [`Executor`]：执行一条已渲染语句并返回原始行流的能力；
//! - [`Transaction`]：事务句柄，持有 `&'a mut Connection`，由
//!   [`Connection::begin_transaction`] 的闭包使用，闭包返回时由核心层统一提交或回滚。
//!
//! # 当前版本的选择
//!
//! 设计文档中这些 trait 的具体签名仍标为待确认；本文件是收敛过程中的第一版骨架：
//!
//! - 连接相关类型（`Statement` / `Params` / `Row` / `FetchStream`）放在 [`Driver`] 上，
//!   这样 [`Connection`] 保持“只描述生命周期”，同时 [`Executor`] 仍然通过连接类型
//!   `T` 取得驱动自己的执行类型；
//! - [`Executor`] 的借用生命周期放在 `execute` 方法上，返回的行流不能比该借用活得更久；
//!   `T` 是连接类型（见 `docs/design/core-traits.md`）。不把 `'a` 放在 trait 上，事务才能
//!   以任意短借用实现 [`Executor`] 并在闭包中执行；
//! - 事务只通过 [`Connection::begin_transaction`] 使用：用户拿到的是闭包参数
//!   `&mut Self::Transaction<'a>`，拿不到事务的所有权；[`Transaction::commit`] /
//!   [`Transaction::rollback`] 消费 `self`，因此无法从这个 `&mut` 手动调用；
//! - 所有 future 都不要求 `Send`，与 compio 的 thread-per-core 模型一致。
//!
//! # 线程模型
//!
//! 本模块的 trait 均不添加 `Send` / `Sync` 约束；连接、事务与行流都必须留在创建它们
//! 的线程上。需要跨线程并发时，由调用方为每个线程分别建立运行时与连接池。

// 本仓库的 trait future 刻意不要求 Send（thread-per-core），因此使用 async fn 而非
// 手写 Future；该 lint 针对的是“无法在 trait 中表达 Send 约束”，这里不受影响。
#![allow(async_fn_in_trait)]

use crate::{Error, Result};

/// 驱动 / 方言类型。
///
/// `Driver` 是 `Pool<D>`、`PoolConnection<D>` 与 `Transaction` 的类型参数，描述某个
/// 数据库驱动的类型级信息。`Model` 元数据与方言无关，同一个模型可以在多个 `Driver`
/// 之间复用；方言在绑定连接池时才由 `D` 确定。
///
/// # 关联类型
///
/// - [`Self::Connection`]：该驱动创建出的连接类型；
/// - [`Self::Config`]：驱动的连接配置（地址、认证、TLS、SQLite 文件路径与 PRAGMA 等）；
/// - [`Self::Dialect`]：该数据库的方言类型；`Dialect` trait 落地后再补上约束；
/// - [`Self::Statement`] / [`Self::Params`]：执行器接受的已渲染语句与绑定参数；
/// - [`Self::Row`]：绑定了行缓冲生命周期的原始行视图；
/// - [`Self::FetchStream`]：在连接上逐行获取结果的游标流。
pub trait Driver: Sized {
    /// 该驱动创建并管理的连接类型。
    type Connection: Connection<Driver = Self>;

    /// 驱动自己的连接配置类型；连接池只保存它，不解释其中的字段。
    type Config;

    /// 驱动 / 方言类型。
    ///
    /// 方言 trait 尚未定稿，因此这里暂时不写 `Dialect` 约束。
    type Dialect;

    /// 已渲染语句的驱动侧表示。
    ///
    /// 公开 API 不接受运行时 SQL 字符串；该类型由查询构建器或 `#[Query]` 生成，
    /// 生命周期 `'a` 用于借用量化前的查询构造数据。
    type Statement<'a>;

    /// 一条语句的绑定参数集合。
    type Params<'a>;

    /// 原始行视图；它借用行数据缓冲，不拥有数据。
    type Row<'a>;

    /// 游标流：逐行产生 [`Self::Row`] 的结果集游标。
    ///
    /// 流的生命周期绑定本次执行对执行器的借用。
    type FetchStream<'a>;

    /// 建立一条新连接。
    ///
    /// 驱动负责自己的握手、认证、TLS 升级或文件打开；连接池只决定何时调用。
    /// `config` 由连接池持有，驱动不得在其生命周期之外保存引用。
    ///
    /// # Errors
    ///
    /// 配置无效、网络失败、认证失败、TLS 失败或协议握手失败时返回 [`crate::Error`]。
    async fn connect(config: &Self::Config) -> Result<Self::Connection>;
}

/// 一条数据库连接的**生命周期**能力。
///
/// 查询与结果获取通过 [`Executor`] 完成，不在本 trait 上暴露；这样连接对象既能被
/// 连接池管理，也不会把某个数据库的执行模型塞进生命周期 trait。
///
/// # 线程模型
///
/// 不要求 `Send`。连接必须与创建它的线程、运行时保持亲和。
pub trait Connection: Sized {
    /// 拥有该连接的驱动类型。
    type Driver: Driver<Connection = Self>;

    /// 在本连接上开启的事务句柄。
    ///
    /// 生命周期 `'a` 与本次 `&'a mut self` 借用绑定；实现类型必须持有该借用，事务存活
    /// 期间连接不能被其他执行器使用。该关联类型只由核心层通过
    /// [`Self::begin_transaction`] 创建和使用。
    type Transaction<'a>: Transaction<'a, Connection = Self> + 'a
    where
        Self: 'a;

    /// 轻量健康检查。
    ///
    /// 执行驱动最轻的往返探测（例如一次 ping），失败表示连接已不可用。连接池在
    /// 心跳和借用前校验时调用。
    ///
    /// # Errors
    ///
    /// 探测失败、超时或传输已断开时返回错误；调用方应把连接视为不可用。
    async fn ping(&mut self) -> Result<()>;

    /// 清理连接上的会话状态，供归还池或复用前调用。
    ///
    /// 清理范围由驱动定义（未提交事务、预编译语句缓存、PRAGMA / 会话变量等）。
    /// 调用方必须能在上一条语句失败之后调用它。
    ///
    /// # Errors
    ///
    /// 清理失败时返回错误，调用方应丢弃连接而不是放回池中。
    async fn reset(&mut self) -> Result<()>;

    /// 同步判断连接是否仍然可用。
    ///
    /// 只做本地、无 IO 的检查（传输已损坏、协议处于不可恢复状态等）；返回 `false`
    /// 的连接绝不能再被复用。真正的连通性由 [`Self::ping`] 验证。
    fn is_usable(&self) -> bool;

    /// 优雅关闭连接。
    ///
    /// 驱动可以在这里发送关闭消息（如 PostgreSQL 的 `Terminate`、MySQL 的
    /// `COM_QUIT`）；调用后连接不应再被使用。
    ///
    /// # Errors
    ///
    /// 关闭消息发送失败时返回错误；调用方仍需确保底层资源被释放。
    async fn close(&mut self) -> Result<()>;

    /// 在闭包中执行一个事务，并自动提交或回滚。
    ///
    /// 本方法先通过 [`Transaction::begin`] 开启事务，再把事务的 `&mut` 借用交给闭包：
    ///
    /// - 闭包返回 `Ok(value)` → 提交事务并返回 `Ok(value)`；
    /// - 闭包返回 `Err(error)` → 回滚事务并返回 `Err(error)`；
    /// - 开启 / 提交 / 回滚本身失败时，错误会转换为 `E` 后返回。若闭包返回 `Err`
    ///   且回滚也失败，当前实现返回回滚错误（优先级见设计文档的待确认项）。
    ///
    /// 用户只拿到 `&mut Self::Transaction<'a>`，拿不到事务的所有权；
    /// [`Transaction::commit`] 与 [`Transaction::rollback`] 都以 `self` 为参数，因此无法
    /// 从闭包参数上手动调用。事务结束后连接恢复可用。
    ///
    /// 闭包必须是 async 闭包（例如 `async |tx| { ... }`），并返回 `Result<T, E>`；`E` 需满足
    /// `From<Error>`。若 `E` 无法从 `?` 与返回值唯一推断，请给闭包写明返回类型，例如
    /// `async |tx| -> Result<T, MyError> { ... }`。
    ///
    /// # 返回值的借用
    ///
    /// 闭包返回的 `T` 不能借用事务内部数据（例如直接返回 `FetchStream<'b>`）；事务在闭包
    /// 返回后立即提交或回滚。需要带出结果时，应在闭包内把结果消费/收集成所有权类型。
    ///
    /// # Errors
    ///
    /// - 驱动开启、提交或回滚事务失败时返回对应 [`Error`]，并转换为 `E`；
    /// - 闭包返回的错误原样透传（回滚失败时除外，见上）。
    ///
    /// # Panic 与取消
    ///
    /// 本方法不捕获 `panic`。若闭包 panic 或 `begin_transaction` 的 future 在等待闭包时
    /// 被取消，提交与回滚都不会执行；连接必须被丢弃或经 [`Self::reset`] 清理，不能直接
    /// 复用。
    async fn begin_transaction<'a, T, E, F>(&'a mut self, f: F) -> Result<T, E>
    where
        F: for<'b> AsyncFnOnce(&'b mut Self::Transaction<'a>) -> Result<T, E>,
        E: From<Error>,
    {
        let mut transaction = <Self::Transaction<'a> as Transaction<'a>>::begin(self)
            .await
            .map_err(E::from)?;
        match f(&mut transaction).await {
            Ok(value) => {
                <Self::Transaction<'a> as Transaction<'a>>::commit(transaction)
                    .await
                    .map_err(E::from)?;
                Ok(value)
            }
            Err(error) => {
                <Self::Transaction<'a> as Transaction<'a>>::rollback(transaction)
                    .await
                    .map_err(E::from)?;
                Err(error)
            }
        }
    }
}

/// 能执行一条已渲染语句的执行器。
///
/// 实现者包括连接、`PoolConnection`、连接池与事务上下文；它们对外表现等价，区别只在
/// 连接如何获取、事务状态如何维护。
///
/// # 类型参数
///
/// - `T`：底层连接类型。`Connection` 以自身作为 `T`，`PoolConnection` 使用其管理的
///   连接类型，而不是 `PoolConnection` 本身。
///
/// `execute` 的借用生命周期是方法级的 `'a`；返回的行流不能比这次借用活得更久。这样
/// 持有 `&'a mut Connection` 的事务类型也可以实现 [`Executor`]。
///
/// # 线程模型
///
/// 不要求 `Send`；行流同样只在当前线程上使用。
pub trait Executor<T: Connection> {
    /// 执行一条已渲染语句，返回逐行获取结果的游标流。
    ///
    /// 语句的 SQL 只能来自编译期元数据（查询构建器或 `#[Query]` 字面量）；参数由
    /// `params` 携带并按方言绑定，不在本层拼接字符串。
    ///
    /// # Errors
    ///
    /// 语句无法发送、数据库返回错误、连接已损坏或参数绑定失败时返回错误。若错误
    /// 使连接进入不可用状态，调用方必须丢弃连接而不是归还池中。
    async fn execute<'a>(
        &'a mut self,
        statement: <<T as Connection>::Driver as Driver>::Statement<'a>,
        params: <<T as Connection>::Driver as Driver>::Params<'a>,
    ) -> Result<<<T as Connection>::Driver as Driver>::FetchStream<'a>>;
}

/// 一个已开启的事务句柄。
///
/// 事务句柄持有开启它的连接借用 `&'a mut Self::Connection`，并实现 [`Executor`] 供
/// 闭包内执行语句。它由 [`Connection::begin_transaction`] 在内部通过
/// [`Transaction::begin`] 创建并交给闭包；用户拿到的只是 `&mut Transaction<'a>`。
///
/// `commit` 与 `rollback` 消费事务值，防止重复提交或回滚。它们不是用户 API：
/// 闭包只拿得到 `&mut`，无法调用按值消费的方法。
///
/// # 实现要求
///
/// 实现类型必须持有 [`Transaction::begin`] 传入的 `&'a mut Self::Connection`，并把
/// 字段对用户隐藏；否则用户可能绕过闭包的事务生命周期。
///
/// # 线程模型
///
/// 不要求 `Send`，事务与开启它的连接留在同一线程上。
pub trait Transaction<'a>: Executor<Self::Connection> + Sized {
    /// 事务所属的连接类型。
    type Connection: Connection;

    /// 在连接上开启事务并返回事务句柄。
    ///
    /// 该方法由 [`Connection::begin_transaction`] 调用，不由用户直接调用。
    ///
    /// # Errors
    ///
    /// 数据库拒绝开始事务、连接已损坏或事务初始化失败时返回错误。
    async fn begin(connection: &'a mut Self::Connection) -> Result<Self>;

    /// 提交事务并消费句柄。
    ///
    /// 该方法由持有事务所有权的核心层调用，不由用户直接调用。
    ///
    /// # Errors
    ///
    /// 提交失败（连接断开、数据库拒绝等）时返回错误；调用方不得把连接归还池中。
    async fn commit(self) -> Result<()>;

    /// 回滚事务并消费句柄。
    ///
    /// 该方法由持有事务所有权的核心层调用，不由用户直接调用。
    ///
    /// # Errors
    ///
    /// 回滚失败（连接断开、数据库拒绝等）时返回错误；调用方不得把连接归还池中。
    async fn rollback(self) -> Result<()>;
}
