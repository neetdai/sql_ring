# 架构与设计决策

本文记录 `sql-ring` 的关键取舍。目标读者是准备维护它、或准备接入新数据库/新运行时的工程师。

## 约束

1. **面向 io_uring**：compio 与 tokio-uring 都是完成式（completion-based）I/O，
   且都是 thread-per-core，socket 类型 `!Send + !Sync`。
2. **禁止 `unsafe`**：workspace lint `unsafe_code = "forbid"`，CI 文本审计。
3. **可维护 / 高内聚低耦合 / 多复用**：池不能知道 SQL；驱动不能知道池；协议编解码不复写。
4. **可测试**：不能依赖"睡一会儿"或真实数据库来验证超时与淘汰逻辑。

## ADR-1：`Io` 采用完成式语义，缓冲区用 `BytesMut`

**背景**：readiness 式接口（`AsyncRead::poll_read`）在 io_uring 上要么额外拷贝，
要么需要 unsafe 的缓冲区所有权转移。

**决策**：`Io::read/write` 接收并归还 `BytesMut`：

```rust
fn read(&mut self, buffer: BytesMut) -> impl Future<Output = (io::Result<usize>, BytesMut)>;
```

**理由**：

- compio 的 `AsyncRead`/`AsyncWrite` 与 tokio-uring 的 `read`/`write` 都是这套语义，
  适配层是零成本的直接转发；
- `BytesMut` 在两端都有原生 `IoBuf`/`IoBufMut` 实现（feature `bytes`），
  且内核直接写入缓冲区内存，读路径零拷贝；
- `Buffered::fill` 用 `split_off`/`unsplit` 把"空闲尾部"交给内核再拼回，
  保持单块分配；`write_all` 用 `split_off(written)` 推进短写，同样不拷贝。

**后果**：协议解析器直接工作在同一块接收缓冲上（`Message::parse(&mut BytesMut)`），
读路径没有中间层拷贝。写入在稳态下复用同一个 `BytesMut`。

**验证**：`crates/sql-ring-compio/tests/tcp.rs` 断言返回缓冲的长度即实读字节数
（这是 `Buffered` 成立的前提）。

## ADR-2：不引入 `Send` 约束，`Send` 性由类型自动传播

**背景**：compio 0.19 与 tokio-uring 0.5 的 TCP socket 都是 `!Send`。
如果池要求 `Send`，它根本无法持有这两类连接。

**决策**：`Pool`、`Connection`、`Driver` 中不出现 `Send`/`Sync` 约束。

**理由**：`Arc<PoolInner<D>>` 的 `Send` 性由 `D` 自动决定：compio 驱动得到 `!Send` 池，
`MockDriver` 得到 `Send` 池。编译器替我们做正确的传播，不需要 feature 开关或两套类型。

**后果 / 使用约束**：在 compio 上池必须留在拥有 ring 的线程（thread-per-core）：
每线程一个池，或用 `compio::dispatcher` 把工作路由过去。文档明确写出，不提供跨线程的假封装。

## ADR-3：core 不 spawn 任务；维护是惰性 + 显式

**背景**：`spawn` 的签名与 `Send` 要求随运行时不同；核心若依赖 spawn，
就会把运行时语义（以及潜在的后台任务泄漏）带进池里。

**决策**：

- 空闲超时、寿命检查、`reset`、`ping` 全部发生在 `acquire` 路径；
- `maintain()` 负责"淘汰过期 + 补足 `min_idle`"，由调用方决定何时执行；
- `run_maintenance(interval)` 返回一个可被任意运行时 spawn 的 future。

**后果**：池在单线程执行器、`LocalPool`、compio、tokio-uring 上行为完全一致；
测试无需后台任务即可确定性验证。代价是空闲清理不是"实时"的——对连接池而言可接受。

## ADR-4：同步归还 + 延迟 `reset`

**背景**：`Drop` 不能 `async`，但脏会话（未关闭的事务）必须在复用前清理。

**决策**：`PoolConnection::drop` 只做同步判定：

1. `!is_usable()` → 直接丢弃（计数 +1，释放槽位）；
2. 否则若 `dirty` 或驱动自报 `needs_reset()` → 打标记后入空闲队列；
3. 先入队、后释放许可（唤醒的等待者一定能拿到刚归还的连接）。

真正的 `reset()` 在下一次 `acquire` 取到该连接时执行；失败则淘汰并继续尝试。

**后果**：release 是 O(1) 且无 I/O；连接池在数据库报错后仍能把会话恢复到干净状态
（PostgreSQL：`ROLLBACK`，对 `E`（失败事务）状态同样有效）。

## ADR-5：自实现公平信号量

**背景**：池需要严格 FIFO、取消安全（`acquire_timeout` 会丢弃 acquire future），
以及"关闭时唤醒所有等待者"。组合现成原语（Notify + 计数器）容易在取消路径丢许可。

**决策**：`sync::Semaphore`，约 200 行，明确的状态机：

- 等待者状态 `WAITING → GRANTED`（由 release CAS 转交许可）或 `WAITING → CANCELLED`；
- future 被丢弃时：若仍 `WAITING` 则留下墓碑由 release 跳过；
  若已 `GRANTED` 但未被消费，则归还许可（回调 `release`），**不会泄漏**；
- `close()` 取出所有等待者、标记取消并唤醒，`acquire()` 返回 `None`。

**验证**：7 个测试覆盖 FIFO 顺序、取消（授予前/授予后）、关闭、try_acquire 不插队。

## ADR-6：复用 `postgres-protocol` 与 `postgres-types`

**背景**：PostgreSQL 线协议的编解码与类型转换是 `tokio-postgres` 多年打磨的结果，
重写既危险又无收益。

**决策**：

- `postgres-protocol` 提供前后端消息编解码、`md5_hash`、`ScramSha256`；
- `postgres-types` 提供 `Type`/`ToSql`/`FromSql`；
- 只自己实现**请求/响应状态机**：`Parse/Bind/Describe/Execute/Sync`、
  `ReadyForQuery` 状态跟踪、错误映射、事务标记。

**后果**：参数与行的类型系统与生态一致（用户已有的 `#[derive(ToSql, FromSql)]` 可直接用）；
驱动代码量集中在状态机，易于审查。已知差异：使用 unnamed statement（每次 Parse），
只缓存参数类型以省掉重复的 `Describe` 往返；不实现 COPY/通知/流水线。

## ADR-7：错误模型分两层

- `PoolError<E>`：`Closed` / `TimedOut` / `Connect(E)` / `Config`；
- `PooledError<E, T>`：`Pool` 与闭包自身的 `Operation` 分开，`Pool::with` 不会吞掉业务错误；
- `PgError`：`Io` / `Db(DbError)` / `Protocol` / `Auth` / `Encode` / `Decode` / `Config`。

`PgError::is_fatal()` 区分"传输/协议损坏"与"服务端报错"：前者把连接标记为不可用，
后者在 `ReadyForQuery` 之后连接仍然可用。池只根据 `Connection::is_usable()` 决定去留。

## 数据流

```
acquire:
  超时(整体) → 信号量取许可(FIFO, 可被 close 唤醒)
            → 循环取空闲连接:
                 过期/不可用 → 丢弃, 继续
                 needs_reset → reset().await 失败则丢弃, 继续
                 test_on_acquire → ping 失败则丢弃, 继续
            → 无空闲 → driver.connect().await
            → PoolConnection(guard)

release (Drop):
  conn 不可用 → 丢弃
  否则 → 标记 needs_reset → 入空闲队列 → 释放许可
```

## 失败模式

| 场景 | 行为 |
|---|---|
| 建连失败 | 许可立即释放；本次 acquire 返回 `PoolError::Connect`，下次重试 |
| 池满 + 有超时 | 等待者 FIFO 排队；到期返回 `TimedOut`，不留悬挂许可 |
| 池满 + `without_acquire_timeout` | 永久等待（文档标注，`close()` 会唤醒） |
| 使用中连接断开 | 驱动返回致命错误；`is_usable() == false`，归还即丢弃 |
| 服务端报错（SQLSTATE） | `PgError::Db`；连接仍可用，`ReadyForQuery` 已消费，流不会错位 |
| 事务 guard 被 drop | 会话标记脏；下次 acquire 前 `ROLLBACK` |
| reset 失败 | 丢弃该连接并继续尝试下一个/新建 |
| 关闭池 | 空闲连接立即 drop；等待者返回 `Closed`；在途连接归还时丢弃 |
| 协议错误 / 流结束 | 连接毒化，绝不进入空闲队列 |

## 扩展点

- **新数据库**：实现 `Connection`（生命周期）与 `Driver`（配置+连接）；
  可用现成 `Connector` 复用传输。
- **TLS**：实现一个 `Connector`，返回包装了 TLS 的 `Io`；协议层无需修改。
  PostgreSQL 的 `SSLRequest` 需要在握手前发送，属于该连接器/驱动的边界。
- **新运行时**：实现 `Io`（转发到其完成式读写）、`Clock`（其 sleep）、`Connector`。
- **可观测性**：`PoolStats` 是快照；如需事件流，可在 `Driver`/`Connection` 外层包装。

## 测试策略

- 时间：`ManualClock`，测试主动 `advance`，从不 sleep；
- 并发：`futures::executor::LocalPool` 驱动多个任务，验证 FIFO 与唤醒；
- 传输：`Duplex`（内存双工）跑完整协议字节流；脚本化服务端独立计算 MD5/SCRAM 校验值；
- 运行时：compio 上跑真实 TCP 回环（Windows 用 IOCP），验证适配层而非模拟；
- 端到端：compio TCP + 脚本化 PG 服务端 + 真实池，验证复用/失效/重连。
