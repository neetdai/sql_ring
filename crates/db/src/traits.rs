//! 驱动无关的核心 trait。
//!
//! 本模块定义驱动必须实现的最小接口：
//!
//! - [`Driver`]：驱动 / 方言类型，负责关联连接、配置、语句与行类型，并建立连接；
//! - [`Connection`]：单条连接的**生命周期**能力、闭包式事务入口与执行器入口；
//! - [`Executor`]：在连接 / 事务借用的生命周期内执行查询，并返回全部行、首行或结果流；
//! - [`Transaction`]：事务句柄，持有 `&'a mut Connection`，由
//!   [`Connection::begin_transaction`] 的闭包使用，闭包返回时由核心层统一提交或回滚。
//!
//! # 当前版本的选择
//!
//! - 连接相关类型（`Statement` / `Params` / `Row`）放在 [`Driver`] 上；`Row` 实现
//!   [`RowView`]。原始行游标由驱动通过 [`Executor::fetch_cursor`] 提供，核心层不再在
//!   [`Driver`] 上保存 `FetchStream<'a>` 关联类型。
//! - [`Executor`] 的 `'a` 是**本次连接 / 事务借用的生命周期**。它实现给
//!   `&'a mut Connection`、`&'a mut Transaction` 这类引用；方法消费 `self`，因此结果流可以
//!   把游标和连接借用一起带走，直到流被消费或关闭。
//! - [`Connection::get_mut_executor`] / [`Transaction::get_mut_executor`] 返回 `&mut Self`；
//!   实现者必须为 `&'a mut Self` 实现 [`Executor`]（具体为
//!   `Executor<'a, Connection = Self>`；事务闭包拿到的 `&mut Transaction` 同样应实现
//!   `Executor`）。
//! - 行解码使用 serde 的 `Deserialize`（业务类型可 `#[derive(serde::Deserialize)]`）：
//!   驱动原始行实现 [`RowView`]，核心把行适配为 serde map；`fetch_*` 的目标类型要求
//!   `DeserializeOwned`。`fetch_all` / `fetch_one` / `fetch_stream` 由 [`Executor`] 的默认
//!   实现统一驱动游标关闭。
//! - 事务只通过 [`Connection::begin_transaction`] 使用：用户拿到的是闭包参数
//!   `&mut Self::Transaction<'a>`，拿不到事务的所有权；[`Transaction::commit`] /
//!   [`Transaction::rollback`] 消费 `self`，因此无法从这个 `&mut` 手动调用。
//! - 所有 future 都不要求 `Send`，与 compio 的 thread-per-core 模型一致。
//!
//! # 线程模型
//!
//! 本模块的 trait 均不添加 `Send` / `Sync` 约束；连接、事务与行流都必须留在创建它们
//! 的线程上。需要跨线程并发时，由调用方为每个线程分别建立运行时与连接池。

// 本仓库的 trait future 刻意不要求 Send（thread-per-core），因此使用 async fn 而非
// 手写 Future；该 lint 针对的是“无法在 trait 中表达 Send 约束”，这里不受影响。
#![allow(async_fn_in_trait)]

use serde::de::DeserializeOwned;

use crate::row::{RowView, from_row};
use crate::stream::{CollectRows, FetchStream, RowCursor};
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
/// - [`Self::Row`]：原始行视图，实现 [`RowView`]，可借用驱动行缓冲的生命周期。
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

    /// 原始行视图；它借用行数据缓冲，不拥有数据，并实现 [`RowView`]。
    type Row<'a>: RowView;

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
/// 查询与结果获取通过 [`Executor`] 完成：调用 [`Self::get_mut_executor`] 取得借用本连接的
/// 执行器，再调用 `fetch_all` / `fetch_one` / `fetch_stream`。连接对象本身不实现
/// [`Executor`]，从而不把某个数据库的执行模型塞进生命周期 trait。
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

    /// 取得借用本连接的执行器。
    ///
    /// 返回的就是 `&mut Self`；实现者必须为 `&'a mut Self` 实现
    /// [`Executor`]（`Connection = Self`）。调用方随后可以调用
    /// `fetch_all` / `fetch_one` / `fetch_stream`，例如：
    /// `connection.get_mut_executor().fetch_all::<Vec<User>>(statement, params).await?`。
    ///
    /// 返回的引用借用 `self`；`fetch_stream` 返回的流会把该借用继续带在游标里，流存活期间
    /// 连接不能被再次使用。
    fn get_mut_executor<'a>(&'a mut self) -> &'a mut Self
    where
        &'a mut Self: Executor<'a, Connection = Self>,
    {
        self
    }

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
    /// 实现类型还必须为 `&'b mut Self::Transaction<'a>` 实现
    /// [`Executor`]（`Connection = Self`）；闭包内的 `&mut Transaction` 才能调用
    /// `fetch_all` 等查询方法。
    ///
    /// 闭包必须是 async 闭包（例如 `async |tx| { ... }`），并返回 `Result<T, E>`；`E` 需满足
    /// `From<Error>`。若 `E` 无法从 `?` 与返回值唯一推断，请给闭包写明返回类型，例如
    /// `async |tx| -> Result<T, MyError> { ... }`。
    ///
    /// # 返回值的借用
    ///
    /// 闭包返回的 `T` 不能借用事务内部数据（例如直接返回 `FetchStream<'b>`）；事务在闭包
    /// 返回后立即提交或回滚。需要带出结果时，应在闭包内把结果消费 / 收集成所有权类型。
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

/// 执行查询并把结果解码为业务类型。
///
/// [`Executor`] 实现给借用了连接 / 事务的引用：`&'a mut Connection`、
/// `&'a mut Transaction` 等。`'a` 是本次连接 / 事务借用的生命周期；每个方法消费 `self`，
/// 因此 future 和结果流可以把该借用的所有权带进游标，直到结果被消费或流被关闭。
///
/// 实现者必须提供 [`Executor::fetch_cursor`]（驱动侧原始游标）；其余方法由默认实现完成，
/// 并在正常 / 错误路径统一关闭游标。
///
/// # 类型参数
///
/// - `'a`：连接 / 事务借用的生命周期；
/// - [`Self::Connection`]：底层连接类型，用于取得 Driver 的 Statement / Params 类型；
/// - [`Self::Cursor`]：驱动实现的原始行游标。
///
/// # 线程模型
///
/// 不要求 `Send`；结果流同样只在当前线程上使用。
pub trait Executor<'a>: Sized {
    /// 底层连接类型。
    type Connection: Connection;

    /// 驱动实现的原始行游标。
    type Cursor: RowCursor + 'a;

    /// 开始一次执行并返回原始游标。
    ///
    /// 这是驱动侧的底层入口；用户通常调用 [`Self::fetch_all`]、[`Self::fetch_one`] 或
    /// [`Self::fetch_stream`]。
    ///
    /// # Errors
    ///
    /// 语句无法发送、数据库返回错误、连接已损坏或参数绑定失败时返回错误。若错误使连接
    /// 进入不可用状态，调用方必须丢弃连接而不是归还池中。
    async fn fetch_cursor<'q>(
        self,
        statement: <<Self::Connection as Connection>::Driver as Driver>::Statement<'q>,
        params: <<Self::Connection as Connection>::Driver as Driver>::Params<'q>,
    ) -> Result<Self::Cursor>;

    /// 取回本次执行的全部行。
    ///
    /// 泛型参数 `O` 是输出容器，例如 `fetch_all::<Vec<User>>(...)` 返回 `Vec<User>`；
    /// 目前 `Vec<T>` 实现了 [`CollectRows`]。游标会在成功以及读取 / 解码失败时关闭。
    ///
    /// # Errors
    ///
    /// - 开始执行失败时返回错误；
    /// - 读取或解码某一行失败时返回该错误（仍会尝试关闭游标）；
    /// - 游标关闭失败时返回关闭错误。
    async fn fetch_all<'q, O>(
        self,
        statement: <<Self::Connection as Connection>::Driver as Driver>::Statement<'q>,
        params: <<Self::Connection as Connection>::Driver as Driver>::Params<'q>,
    ) -> Result<O>
    where
        O: CollectRows,
    {
        let mut cursor = self.fetch_cursor(statement, params).await?;
        let mut rows = Vec::new();
        let result: Result<()> = loop {
            match cursor.next().await {
                Ok(Some(raw)) => {
                    let decoded: Result<O::Row> = from_row(&raw);
                    match decoded {
                        Ok(row) => rows.push(row),
                        Err(error) => break Err(error),
                    }
                }
                Ok(None) => break Ok(()),
                Err(error) => break Err(error),
            }
        };

        let closed = cursor.close().await;
        match result {
            Ok(()) => {
                closed?;
                Ok(O::from_rows(rows))
            }
            Err(error) => {
                let _ = closed;
                Err(error)
            }
        }
    }

    /// 取回本次执行的第一行并关闭游标。
    ///
    /// 读取到第一行后立即关闭游标，后续行被丢弃。0 行返回 [`Error::NotFound`]。
    ///
    /// # Errors
    ///
    /// - 开始执行失败时返回错误；
    /// - 0 行时返回 [`Error::NotFound`]；
    /// - 第一行解码失败时返回解码错误（仍会尝试关闭游标）；
    /// - 游标关闭失败时返回关闭错误。
    async fn fetch_one<'q, R>(
        self,
        statement: <<Self::Connection as Connection>::Driver as Driver>::Statement<'q>,
        params: <<Self::Connection as Connection>::Driver as Driver>::Params<'q>,
    ) -> Result<R>
    where
        R: DeserializeOwned,
    {
        let mut cursor = self.fetch_cursor(statement, params).await?;
        let result = {
            let next = cursor.next().await;
            match next {
                Ok(Some(raw)) => {
                    let decoded: Result<R> = from_row(&raw);
                    decoded
                }
                Ok(None) => Err(Error::NotFound),
                Err(error) => Err(error),
            }
        };

        let closed = cursor.close().await;
        match result {
            Ok(row) => {
                closed?;
                Ok(row)
            }
            Err(error) => {
                let _ = closed;
                Err(error)
            }
        }
    }

    /// 执行查询并返回逐行解码的结果流。
    ///
    /// 返回的 [`FetchStream`] 拥有游标；流存活期间连接仍被借用。使用
    /// [`FetchStream::map`] 或 `next` + `close` 消费；流正常结束或闭包返回错误时，`map`
    /// 会在返回前关闭游标。
    ///
    /// # Errors
    ///
    /// 开始执行失败时返回错误；游标的读取 / 解码 / 关闭错误在消费流时返回。
    async fn fetch_stream<'q, R>(
        self,
        statement: <<Self::Connection as Connection>::Driver as Driver>::Statement<'q>,
        params: <<Self::Connection as Connection>::Driver as Driver>::Params<'q>,
    ) -> Result<FetchStream<Self::Cursor, R>>
    where
        R: DeserializeOwned,
    {
        let cursor = self.fetch_cursor(statement, params).await?;
        Ok(FetchStream::new(cursor))
    }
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
/// - 实现类型必须持有 [`Transaction::begin`] 传入的 `&'a mut Self::Connection`，并把
///   字段对用户隐藏；否则用户可能绕过闭包的事务生命周期；
/// - 必须为 `&'b mut Self` 实现 [`Executor`]（`Connection = Self::Connection`），这样
///   闭包参数 `&mut Transaction` 才能调用 `fetch_all` 等查询方法。
///
/// # 线程模型
///
/// 不要求 `Send`，事务与开启它的连接留在同一线程上。
pub trait Transaction<'a>: Sized {
    /// 事务所属的连接类型。
    type Connection: Connection;

    /// 取得借用本事务的执行器。
    ///
    /// 返回的就是 `&mut Self`；用于在事务闭包内连续执行多条查询。每次调用都会重新借用
    /// 事务，因此不会把闭包参数 `&mut Transaction` 移动走。实现者必须为 `&'a mut Self`
    /// 实现 [`Executor`]（`Connection = Self::Connection`）。
    fn get_mut_executor<'b>(&'b mut self) -> &'b mut Self
    where
        &'b mut Self: Executor<'b, Connection = Self::Connection>,
    {
        self
    }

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
