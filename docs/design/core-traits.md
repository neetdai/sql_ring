# 核心 trait 分层与执行模型（草案）

状态：以下类型分工与执行方向 ✅ 已确认（维护者，2026-12-31）；trait 的具体签名、关联类型与
生命周期仍 ❓（2027-01-01 已收敛闭包事务与 `Executor` 生命周期，见下）。

实现进度（2027-01-01）：第一版 trait 骨架已落在 `crates/db/src/traits.rs`，其中
`Driver` 关联 `Connection` / `Config` / `Dialect` / `Statement` / `Params` / `Row` /
`FetchStream` 并提供 `connect`；`Connection` 提供 `ping` / `reset` / `is_usable` /
`close` / `begin_transaction` 与 `Transaction` GAT；`Executor<T>` 的借用生命周期在
`execute` 方法上，返回 `FetchStream<'a>`；`Transaction` 提供 `begin` / `commit` /
`rollback` 与 `Connection` 关联类型，并实现 `Executor`。闭包事务由
`Connection::begin_transaction` 统一驱动：闭包返回 `Ok` 提交、`Err` 回滚，不向用户返回事务
guard；下方 §3 的待确认项继续保留（第 6 项已收敛）。

## 1. 类型分工

- ✅ `Pool<D: Driver>` 与 `PoolConnection<D: Driver>` 是核心层的**具体类型（struct）**，
  不是驱动实现的 trait。`Pool` 管理连接生命周期与池策略，`PoolConnection` 是池管理的 RAII guard。
- ✅ `Driver` / `Connection` 是驱动实现的 trait；`Connection` 是底层连接，`PoolConnection` 是
  池管理的 RAII guard，持有连接并负责归还或关闭。
- ✅ `Executor` 与 `Transaction` 以 **trait** 形式定义。原因：各数据库执行器与事务实现的共性
  尚未确定；先用 trait 约束，待 PostgreSQL / MySQL 等实现后再收敛，不把未知差异提前固化成
  关联类型。
- ✅ `PoolConnection` 与 `Connection` 的执行入口语义等价：`pool_connection.execute(...)` 与
  `connection.execute(...)` 应对同一连接得到等价行为。`PoolConnection` 只负责池纳管，不改变执行
  语义。
- ✅ `Executor<T>` 的类型参数 `T` 是**连接类型**：`Connection` 使用自身作为 `T`，
  `PoolConnection` 使用其管理的连接类型作为 `T`；不是 `PoolConnection` 类型本身。
  借用生命周期 `'a` 在 `execute` 方法上（2027-01-01 调整），这样持有连接借用的事务也能实现
  `Executor`。
- ✅ 事务入口是闭包式的 `Connection::begin_transaction`（2027-01-01 调整：原为
  `PoolConnection::transaction`；池纳管连接后续由 `PoolConnection` 以同一语义转发）。
  - 不单独公开 `begin` / `commit` / `rollback`；`Transaction::begin` / `commit` / `rollback`
    是驱动与核心层的生命周期操作，`commit` / `rollback` 按值消费句柄，闭包只拿到 `&mut`。
  - `begin_transaction` **直接接受闭包**，不返回单独的事务 guard；闭包参数
    `&mut Self::Transaction<'a>` 提供事务内的执行上下文。
  - 闭包返回 `Ok` → 提交，返回 `Err` → 回滚；错误传播与 `E: From<Error>` 沿用
    [core-pool.md](core-pool.md) §3。
  - `Pool` 层是否保留自动获取连接的事务便捷入口，以及 `PoolConnection` 的转发命名，见待确认。

## 2. 执行、行视图与流

- ✅ 执行结果以**原始行视图**表示（当前草案暂记作 `Rows<'b>`；`'b` 绑定行数据缓冲）。
  业务模型通过 `Deserialize` 从原始行视图转换；业务模型本身不是行视图。
- ✅ 行视图的借用生命周期使用 **GAT** 表达；不采用回调闭包，因为需要支持游标获取中途中断。
- ✅ 目标是尽量零拷贝：不需要所有权时不复制，行视图借用输入缓冲；单行/流式接口允许借用行缓冲。
- ✅ 游标中断入口位于 `FetchStream`：`abort(self)` 用于在游标获取中途中断本次执行；
  `Executor` 不提供 `cancel`。

## 3. 待确认（本次未记录为结论）

1. `Executor` / `Transaction` 的完整 trait 签名：`execute` 是返回执行器对象还是直接执行；
   `PoolConnection` / `Connection` 是返回 `impl Executor<...>` 还是自身实现 / Deref；关联类型
   （`Statement` / `Rows` / `FetchStream`）与生命周期如何安排。
2. 原始行视图的公共抽象：各驱动是否共用 `RowView` / `Row<'row>` 接口，还是各自实现；
   `Deserialize` 的最终方法签名。
3. GAT 的具体位置（`Executor`、`FetchStream` 还是行视图类型）与 `FetchStream::Item` 的生命周期；
   `Rows<'b>` 与流的生命周期关系。
4. 零拷贝与批量 API：`fetch_all` / `Vec<T>` 对借用模型的所有权策略。
5. `FetchStream::abort` 的语义：只用于游标挂起后停止，还是也能取消阻塞中的 `next`；连接清理、
   复用或毒化；是否需要独立的取消句柄。
6. ✅ 已确认（2027-01-01）：`Transaction` 是 `Connection` 的 GAT（`Transaction<'a>`），闭包
   参数为 `&mut Self::Transaction<'a>`，`Transaction` 实现 `Executor`；入口为
   `Connection::begin_transaction`。仍待确认：`Pool` / `PoolConnection` 是否保留便捷事务入口
   及命名。
7. 驱动层细节：`Driver` / `Connection` 的 `Config` 与 `connect` 归属、`Statement` 的参数与
   占位符、`Dialect`、错误类型统一、`ping` 的可变性等。
8. 连接池配置、心跳、guard 的具体实现仍见 [core-pool.md](core-pool.md) §2.7 与 §3.1。
