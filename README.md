# sql-ring

面向 io_uring 运行时的数据库连接池，协议与运行时都可插拔。

`sql-ring` 把"数据库客户端"拆成五个窄接口：`Io`（完成式字节流）、`Clock`（时间与睡眠）、
`Connection`（连接生命周期）、`Connector`（建立传输）、`Driver`（创建连接）。
连接池只依赖这五个接口，因此同一份池逻辑可以跑在 compio、tokio-uring 和内存测试
通道上；同一份驱动可以跑在任意实现了 `Io` 的传输上。

- **零 `unsafe`**：workspace 级 `unsafe_code = "forbid"`，CI 另有文本审计。
- **完成式 I/O**：`read`/`write` 拥有 `BytesMut`，与 io_uring / IOCP 的缓冲区语义一致，
  读写零拷贝；`Buffered` 用同一块分配做增量组帧。
- **公平连接池**：严格 FIFO、取消安全、`acquire_timeout`、空闲/寿命淘汰、
  `test_on_acquire`、延迟 `reset`、统计、优雅关闭、`min_idle` 维护。
- **可插拔协议**：已提供 PostgreSQL 驱动（Trust/Cleartext/MD5/SCRAM-SHA-256、
  扩展查询、二进制参数、`FromSql` 行解码、事务回滚、SQLSTATE）；
  新增数据库只需实现 `Connection` + `Driver`。
- **可测试性**：`ManualClock` + `MockDriver` + 内存双工，测试不 sleep、不连网、不依赖数据库。

## 快速开始

```rust
use sql_ring::pg::{PgConfig, PgDriver};
use sql_ring::{CompioClock, CompioConnector, Pool, PoolConfig};

let driver = PgDriver::new(
    PgConfig::builder()
        .host("localhost")
        .user("app")
        .password("secret")
        .database("app")
        .build()?,
    CompioConnector,   // compio TCP（Linux io_uring / Windows IOCP）
    CompioClock,
);

let pool = Pool::new(
    driver,
    PoolConfig::builder()
        .max_size(8)
        .min_idle(1)
        .acquire_timeout(std::time::Duration::from_secs(5))
        .build()?,
);

// 用完即还：guard 析构时同步归还，脏会话在下次 acquire 前 ROLLBACK。
let result = pool
    .with(async |client| client.query("SELECT $1::int4 + 1", &[&41i32]).await)
    .await?;
let sum: i32 = result.rows()[0].get(0)?;
```

完整示例见 [`crates/sql-ring/examples/compio_postgres.rs`](crates/sql-ring/examples/compio_postgres.rs)，
以及无需数据库即可运行的 [`pool_policies.rs`](crates/sql-ring-testkit/examples/pool_policies.rs)。

## 架构

```
                    ┌───────────────────────────┐
                    │  sql-ring（门面 / feature）│
                    └─────────────┬─────────────┘
                                  │
   ┌──────────────────┬───────────┴────────────┬─────────────────────┐
   │ sql-ring-core    │ sql-ring-compio        │ sql-ring-postgres   │
   │                  │                        │                     │
   │  Io / Buffered   │  CompioIo              │  PgClient<I>        │
   │  Clock           │  CompioClock           │  PgDriver<C, K>     │
   │  Connection      │  CompioConnector       │  auth / row / error │
   │  Connector       │                        │                     │
   │  Driver          ├────────────────────────┤                     │
   │  Pool            │ sql-ring-tokio-uring   │                     │
   │  Semaphore       │  （Linux，同构实现）    │                     │
   └────────┬─────────┴────────────────────────┴─────────────────────┘
            │
   ┌────────┴─────────┐
   │ sql-ring-testkit │  ManualClock / MockDriver / Duplex（内存双工）
   └──────────────────┘
```

依赖方向单一：`core` 不依赖任何运行时与协议；适配层依赖 `core`；PG 驱动只依赖 `core`
和纯编解码库（`postgres-protocol`、`postgres-types`）；`testkit` 只依赖 `core`。

## 连接池语义

| 设置 | 默认 | 行为 |
|---|---|---|
| `max_size` | 10 | 同时存活的连接上限，由公平信号量保证 |
| `min_idle` | 0 | `maintain()` 尝试维持的空闲连接数 |
| `acquire_timeout` | 30s | 包含建连时间；超时返回 `PoolError::TimedOut` |
| `idle_timeout` | 10min | 空闲超时后在 acquire/维护时淘汰 |
| `max_lifetime` | 30min | 连接总寿命，到期即淘汰（防止服务端/中间件强制断链） |
| `test_on_acquire` | true | 复用前 `ping`，失败则淘汰并重建 |
| `reuse` | LIFO | LIFO 复用最热的连接，FIFO 优先淘汰最旧的 |
| `close()` | – | 丢弃空闲连接、唤醒等待者返回 `Closed` |

关键实现约束：

- **归还同步**：`PoolConnection::drop` 不等待 I/O。连接坏了直接丢弃；会话脏则打标记，
  真正的 `reset()`（PG 是 `ROLLBACK`）推迟到下次 `acquire`。
- **核心不 spawn**：没有后台任务依赖。`maintain()` 由调用方按需或定时调用；
  `run_maintenance(interval)` 可直接交给运行时 spawn。
- **无 `Send` 约束**：compio / tokio-uring 的 socket 是 `!Send`（thread-per-core），
  因此池不强制 `Send`；当驱动本身可 `Send` 时，池自动可 `Send`。

## 五个接口

| 接口 | 职责 | 现成实现 |
|---|---|---|
| `Io` | 完成式读写：`read(BytesMut) -> (Result<usize>, BytesMut)` | `CompioIo`、`TokioUringIo`、测试 `Duplex` |
| `Clock` | `now()` 与被运行时驱动的 `sleep` | `CompioClock`、`TokioUringClock`、`ManualClock` |
| `Connection` | `is_usable` / `needs_reset` / `ping` / `reset` / `close` | `PgClient<I>`、`MockConnection` |
| `Connector` | 建立传输（`host:port` → `Io`） | `CompioConnector`、`TokioUringConnector` |
| `Driver` | 组合配置、传输、时钟，创建连接 | `PgDriver<C, K>`、`MockDriver` |

## 扩展新的数据库

1. 实现协议的客户端类型 `MyClient<I: Io>`，并实现 `sql_ring_core::Connection`
   （健康检查、会话重置、优雅关闭）；
2. 写一个组合了配置 + `Connector` + `Clock` 的 `Driver`，`connect()` 里建流并握手；
3. 连接池、超时、淘汰、统计、测试时钟全部复用，无需改动 `core`。

PostgreSQL 驱动就是按这个流程写的，可作为模板。

## 运行时差异与限制

- **compio**：Linux 上走 io_uring，Windows 上走 IOCP；socket 为 `!Send`。
  每核一个运行时、每线程一个池（thread-per-core），或使用 `compio::dispatcher` 路由。
- **tokio-uring**：仅 Linux（内核 5.10+），当前线程式运行时，资源 `!Send`；
  Windows/macOS 上该 crate 编译为空库，CI 在 Linux 单独验证。
- **TLS 未实现**：`Connector` 是接入点（可在其上包一层 TLS stream），协议层无需改动。
- **PostgreSQL 范围**：不支持 `COPY`、`LISTEN/NOTIFY`、流水线；预处理语句使用 unnamed
  statement（每次 Parse），仅缓存参数类型以避免额外 `Describe` 往返。
- **acquire 不会重试业务查询**：连接在使用中失效时，查询返回错误，调用方重试；
  池会在下次 acquire 时丢弃坏连接并重建。

## 测试

```text
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- `core`：43 个确定性测试（信号量 FIFO/取消/关闭、池生命周期与统计、配置校验、
  `Buffered` 短写/分帧/EOF、`ManualClock`）；
- `compio`：3 个真实 TCP 回环测试（Windows IOCP 上验证）；
- `postgres`：7 个脚本化协议测试（含独立实现的 SCRAM 服务端校验）+ 1 个端到端测试
  （compio TCP + 真驱动 + 真池：复用 → 失效检测 → 丢弃 → 重连）；
- `tokio-uring`：同构回环测试，需要内核支持 io_uring（本地 Windows 无法运行，由 CI 覆盖）。

## 目录

```
crates/
  sql-ring-core/        池引擎、I/O 与时钟抽象、公平信号量
  sql-ring-compio/      compio 适配（Io/Clock/Connector）
  sql-ring-tokio-uring/ tokio-uring 适配（Linux）
  sql-ring-postgres/    PostgreSQL 驱动（协议、认证、行、事务）
  sql-ring-testkit/     测试替身（ManualClock/MockDriver/Duplex）
  sql-ring/             门面 crate（feature 组合）
docs/architecture.md    设计决策（ADR）与失败模式
```
