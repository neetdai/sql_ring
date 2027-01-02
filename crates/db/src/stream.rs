//! 原始行游标与高层结果流。
//!
//! 驱动实现 [`RowCursor`]（[`crate::Executor::fetch_cursor`] 的返回值）；核心层用
//! [`FetchStream`] 包装游标，负责把原始行解码成目标类型，并在正常 / 错误路径统一关闭
//! 游标。
//!
//! # 线程模型
//!
//! 游标与结果流都不要求 `Send`：它们借用连接或执行器，必须留在创建它们的线程上。

// 与 traits 模块相同：本仓库的 future 不需要 Send，因此使用 async fn 而非手写 Future。
#![allow(async_fn_in_trait)]

use std::marker::PhantomData;

use crate::row::{Deserialize, RowView};
use crate::{Error, Result};

/// 驱动实现的原始行游标。
///
/// 游标借用开启它的执行器；[`RowCursor::next`] 返回的行可以借用游标拥有的缓冲。游标必须
/// 在不再使用时调用 [`RowCursor::close`]，或由 [`FetchStream`] 代为关闭。
pub trait RowCursor {
    /// 当前行视图类型；生命周期 `'a` 与本次 [`RowCursor::next`] 对游标的借用绑定。
    type Row<'a>: RowView
    where
        Self: 'a;

    /// 读取下一行；没有更多行时返回 `None`。
    ///
    /// # Errors
    ///
    /// 读取或解析下一行失败时返回错误；调用方仍应关闭游标。
    async fn next(&mut self) -> Result<Option<Self::Row<'_>>>;

    /// 关闭游标并释放服务端 / 引擎资源。
    ///
    /// # Errors
    ///
    /// 关闭失败（连接断开、协议拒绝等）时返回错误。
    async fn close(self) -> Result<()>;
}

/// 逐行解码的结果流。
///
/// `FetchStream` 拥有原始游标；游标可以借用连接，因此流存活期间连接仍被借用。正常取完、
/// 解码失败或闭包返回错误时，都应走 [`FetchStream::map`] / [`FetchStream::close`] 的关闭
/// 路径。Future 被取消或 `panic` 时无法在 `Drop` 中 `await` 关闭游标，驱动应在游标的
/// `Drop` 中把连接标记为不可复用以兜底。
pub struct FetchStream<C: RowCursor, R> {
    cursor: C,
    _row: PhantomData<fn() -> R>,
}

impl<C: RowCursor, R> FetchStream<C, R> {
    pub(crate) fn new(cursor: C) -> Self {
        Self {
            cursor,
            _row: PhantomData,
        }
    }
}

impl<C: RowCursor, R> FetchStream<C, R>
where
    for<'row> R: Deserialize<'row>,
{
    /// 读取并解码下一行；没有更多行时返回 `None`。
    ///
    /// 读到末尾不会自动关闭游标；调用方需要在迭代结束后调用 [`Self::close`]，或直接使用
    /// [`Self::map`]。
    ///
    /// # Errors
    ///
    /// 游标读取失败或解码失败时返回错误；此时游标仍未关闭。
    pub async fn next(&mut self) -> Result<Option<R>> {
        let Some(raw) = self.cursor.next().await? else {
            return Ok(None);
        };
        Ok(Some(R::deserialize(&raw)?))
    }

    /// 关闭游标。
    ///
    /// # Errors
    ///
    /// 关闭失败时返回错误。
    pub async fn close(self) -> Result<()> {
        self.cursor.close().await
    }

    /// 中途停止读取并关闭游标；等价于 [`Self::close`]。
    ///
    /// 用于在流式处理中途放弃剩余行；关闭后连接才恢复可用。
    ///
    /// # Errors
    ///
    /// 关闭失败时返回错误。
    pub async fn abort(self) -> Result<()> {
        self.close().await
    }

    /// 消费流，逐行调用 async 闭包，并统一关闭游标。
    ///
    /// 闭包必须返回 `Result<T, E>`；流正常结束、闭包返回 `Err`、游标读取或解码失败时，都会
    /// 先 `await` 关闭游标再返回。闭包错误优先于关闭错误：此时关闭失败会被丢弃，避免覆盖
    /// 原始业务错误。
    ///
    /// # Errors
    ///
    /// - 闭包返回的错误原样透传（类型 `E`）；
    /// - 游标读取 / 解码 / 关闭失败转换为 `E`（要求 `E: From<Error>`）。
    pub async fn map<T, E, F>(mut self, mut f: F) -> Result<Vec<T>, E>
    where
        F: AsyncFnMut(R) -> Result<T, E>,
        E: From<Error>,
    {
        let mut output = Vec::new();
        let result: Result<(), E> = loop {
            match self.next().await {
                Ok(Some(row)) => match f(row).await {
                    Ok(value) => output.push(value),
                    Err(error) => break Err(error),
                },
                Ok(None) => break Ok(()),
                Err(error) => break Err(error.into()),
            }
        };

        let closed = self.close().await;
        match result {
            Ok(()) => {
                closed.map_err(E::from)?;
                Ok(output)
            }
            Err(error) => {
                let _ = closed;
                Err(error)
            }
        }
    }
}

/// `fetch_all` 的输出类型。
///
/// 目前只为 `Vec<T>` 提供实现；`T` 必须是可解码为任意行长度的所有权类型。
pub trait CollectRows: Sized {
    /// 单行解码目标类型。
    type Row: for<'row> Deserialize<'row>;

    /// 从所有解码后的行构造 `Self`。
    fn from_rows<I>(rows: I) -> Self
    where
        I: IntoIterator<Item = Self::Row>;
}

impl<T> CollectRows for Vec<T>
where
    T: for<'row> Deserialize<'row>,
{
    type Row = T;

    fn from_rows<I>(rows: I) -> Self
    where
        I: IntoIterator<Item = T>,
    {
        rows.into_iter().collect()
    }
}
