# 核心 trait 分层与执行模型（草案）

状态：以下类型分工与执行方向 ✅ 已确认（维护者，2026-12-31）；trait 的具体签名、关联类型与
生命周期仍 ❓（2027-01-02 已落地 `Executor<'a>`、取行 API 与结果流，见下）。

实现进度（2027-01-02）：第一版 trait 骨架已落在 `crates/db/src/traits.rs`，行视图 / serde
反序列化在 `crates/db/src/row.rs`，游标与结果流在 `crates/db/src/stream.rs`：

- `Driver` 关联 `Connection` / `Config` / `Dialect` / `Statement` / `Params` / `Row` 并提供
  `connect`；`Row` 实现 `RowView`，`Driver` 不再关联 `FetchStream`。
- `Connection` 提供 `ping` / `reset` / `is_usable` / `close` / `get_mut_executor` /
  `begin_transaction` 与 `Transaction` GAT。
- `Executor<'a>` 实现给 `&'a mut Connection` / `&'a mut Transaction` 等引用，提供
  `fetch_cursor`（驱动底层入口）以及默认的 `fetch_all` / `fetch_one` / `fetch_stream`。
- `Transaction` 提供 `begin` / `commit` / `rollback`、`get_mut_executor` 与 `Connection` 关联
  类型；事务闭包参数的 `&mut Transaction` 同样实现 `Executor`。闭包事务由
  `Connection::begin_transaction` 统一驱动：闭包返回 `Ok` 提交、`Err` 回滚，不向用户返回事务
  guard。
- `RowCursor` 由驱动实现；核心 `FetchStream<Cursor, R>` 通过 serde 把原始行解码成目标类型，
  并负责 `map` 与关闭游标。
- `fetch_one` 0 行返回 `Error::NotFound`（该变体已新增）。

上方 §3 的待确认项继续保留（已收敛项见对应条目）。

## 1. 类型分工

- ✅ `Pool<D: Driver>` 与 `PoolConnection<D: Driver>` 是核心层的**具体类型（struct）**，
  不是驱动实现的 trait。`Pool` 管理连接生命周期与池策略，`PoolConnection` 是池管理的 RAII guard。
- ✅ `Driver` / `Connection` 是驱动实现的 trait；`Connection` 是底层连接，`PoolConnection` 是
  池管理的 RAII guard，持有连接并负责归还或关闭。
- ✅ `Executor` 与 `Transaction` 以 **trait** 形式定义。原因：各数据库执行器与事务实现的共性
  尚未确定；先用 trait 约束，待 PostgreSQL / MySQL 等实现后再收敛。
- ✅ `PoolConnection` 与 `Connection` 的执行入口语义等价：都通过 `Executor<'a>` 执行查询，
  `PoolConnection` 只负责池纳管，不改变执行语义。
- ✅ `Executor<'a>` 的 `'a` 是**本次连接 / 事务借用的生命周期**（2027-01-02 调整）；实现给
  `&'a mut Connection`、`&'a mut Transaction` 等引用。方法消费 `self`，因此结果流可以拥有
  游标和连接借用；`Connection` / `Transaction` 本身不实现 `Executor`。
- ✅ `Connection::get_mut_executor()` 返回 `&mut Self`；`&mut Self` 必须实现 `Executor`。
  结果流是核心具体类型 `FetchStream<Cursor, R>`，`Driver` / `Connection` 不再有
  `FetchStream<'a>` 关联类型。
- ✅ 事务入口是闭包式的 `Connection::begin_transaction`（2027-01-01 调整：原为
  `PoolConnection::transaction`；池纳管连接后续由 `PoolConnection` 以同一语义转发）。
  - 不单独公开 `begin` / `commit` / `rollback`；`Transaction::begin` / `commit` / `rollback`
    是驱动与核心层的生命周期操作，`commit` / `rollback` 按值消费句柄，闭包只拿到 `&mut`。
  - `begin_transaction` **直接接受闭包**，不返回单独的事务 guard；闭包参数
    `&mut Self::Transaction<'a>` 提供事务内的执行上下文；`&mut Self::Transaction<'a>`
    还需要实现 `Executor`。`Transaction::get_mut_executor()` 返回 `&mut Transaction`，用于在
    同一闭包内连续执行多条查询。
  - 闭包返回 `Ok` → 提交，返回 `Err` → 回滚；错误传播与 `E: From<Error>` 沿用
    [core-pool.md](core-pool.md) §3。
  - `Pool` 层是否保留自动获取连接的事务便捷入口，以及 `PoolConnection` 的转发命名，见待确认。

## 2. 执行、行视图与流

- ✅ 执行结果以**原始行视图**表示：`RowCursor::Row<'a>` 实现 `RowView`；业务模型通过 serde 的
  `Deserialize` 解码（模型端可 `#[derive(serde::Deserialize)]`；`fetch_*` 目标要求
  `DeserializeOwned`），业务模型本身不是行视图。
- ✅ 行视图的借用生命周期用 **GAT** 表达（`RowCursor::Row<'a>`）；核心在 `row.rs` 把
  `RowView` 适配为 serde map，`Deserialize<'de>` 绑定行缓冲的借用生命周期。不采用回调闭包，
  以支持游标获取中途中断。
- ✅ 目标是尽量零拷贝：不需要所有权时不复制，行视图借用输入缓冲；单行 / 流式接口允许借用
  行缓冲。`fetch_all` / `fetch_one` 当前解码为拥有所有权的目标类型；借用型模型的缓冲归属
  仍待确认。
- ✅ 游标中断入口位于 `FetchStream`：`abort(self)`（与 `close(self)` 等价）用于中途停止本次
  执行；`Executor` 不提供 `cancel`。`map`、`fetch_all`、`fetch_one` 在正常 / 错误路径都会
  `await` 关闭游标；Future 被取消或 panic 时无法在 `Drop` 中 `await`，由驱动在游标 `Drop`
  中毒化连接。
- ✅ `fetch_all` / `fetch_one` / `fetch_stream` 是 `Executor` 的默认方法，基于驱动的
  `fetch_cursor` 实现；`fetch_all` 的输出容器通过 `CollectRows` 抽象（当前实现 `Vec<T>`）。
  `fetch_one` 取第一行后关闭游标，0 行返回 `Error::NotFound`。

## 3. 待确认（未记录为结论的项）

1. `PoolConnection` / `Pool` 如何实现 `Executor`，以及是否保留 `get_mut_executor` 之外的便捷入口；
   `PoolConnection` 与 `Connection` 的 `Executor` 实现是否完全复用。
2. `RowView` 与 serde 行反序列化适配的最终签名与零拷贝边界：`ValueRef` 当前覆盖 Null / Integer /
   Real / Text / Blob；是否需要列类型、更多值类型、借用型模型（非 `DeserializeOwned`）的
   RowSet 绑定。
3. `CollectRows` 是否扩展到 `Vec<T>` 之外的容器，以及 `fetch_one` 对多行的语义（当前取第一行）。
4. `FetchStream::abort` / `close` 对阻塞中的 `next` 的取消语义、连接清理、复用或毒化，是否
   需要独立取消句柄。
5. `Executor` / `Transaction` 的更多细节：`fetch_cursor` 的公开程度、Statement / Params 的查询
   打包方式、`PoolConnection` 的返回类型。
6. ✅ 已确认（2027-01-02）：`Executor<'a>` 实现给 `&'a mut Connection` / `&'a mut Transaction`；
   `get_mut_executor()` 返回 `&mut Self`；`Driver` 移除 `FetchStream<'a>`；结果流由核心
   `FetchStream<Cursor, R>` 表示。仍待确认：`Pool` / `PoolConnection` 的便捷事务入口及命名。
7. 驱动层细节：`Driver` / `Connection` 的 `Config` 与 `connect` 归属、`Statement` 的参数与
   占位符、`Dialect`、错误类型统一、`ping` 的可变性等。
8. 连接池配置、心跳、guard 的具体实现仍见 [core-pool.md](core-pool.md) §2.7 与 §3.1。
