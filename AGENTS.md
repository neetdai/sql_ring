# AGENTS.md

本文件为协作 Agent 与开发者提供项目约定。修改代码、文档或测试前请先阅读。

## 项目定位

`sql-ring` 是面向 `compio`（io_uring / IOCP）完成式运行时的类型安全数据库访问库，
核心由**连接池 + 可插拔驱动**组成。

核心目标：

- **类型安全**：参数与行解码复用 `postgres-types` 的 `ToSql` / `FromSql`，API 借助 Rust 类型系统表达约束。
- **低耦合、高内聚**：连接池不知道 SQL，驱动不知道池；协议只依赖五个窄接口。
- **内置连接池**：公平 FIFO、取消安全、超时/寿命/空闲淘汰、延迟 `reset`、统计、优雅关闭。
- **用户友好**：配置通过 builder 校验，RAII guard 用完即还，错误分层清晰。
- **文档与测试齐全**：公开项均有 rustdoc；测试确定性、不 sleep、不依赖真实数据库。
- **多数据库**：当前支持 PostgreSQL；后续按同一模板扩展 MySQL、SQLite 等。

## 硬性红线（必须遵守）

1. **禁止 `unsafe`**
   - workspace lint 为 `unsafe_code = "forbid"`，每个 crate 的 `lib.rs` 保留 `#![forbid(unsafe_code)]`。
   - CI 会扫描 `crates/**/*.rs` 中所有独立单词 `unsafe`（包括注释与文档注释）并直接失败；
     不要在 `.rs` 文件里写入该词，也不要通过引入不安全代码绕过此限制。
2. **根 `Cargo.toml` 保持 virtual workspace**
   - 不得添加 `[package]`。公开包是 `crates/sql-ring`（包名 `sql-ring`）。
3. **依赖方向单向**
   - `sql-ring-core` 只依赖 `bytes` / `futures-util` / `thiserror` / `tracing`，不得依赖任何运行时或数据库协议。
   - 运行时适配层（`sql-ring-compio`）与驱动（`sql-ring-postgres`）只依赖 `core`。
   - `sql-ring-testkit` 只依赖 `core`；生产代码不得依赖 `testkit`。
   - 门面 `crates/sql-ring` 通过 feature（`compio` 默认、`postgres`）重导出，
     新增能力必须通过 feature 开关接入，保持默认依赖精简。
4. **`core` 不出现 `Send` / `Sync` 约束**
   - compio 的 socket 是 `!Send`（thread-per-core）。池的 `Send` 性由驱动类型自动传播，
     禁止为“支持跨线程”而强加约束或提供假封装。
5. **`core` 不 spawn 后台任务**
   - 过期检查、`reset`、`ping` 均发生在 `acquire` 路径；维护由调用方显式调用
     `maintain()` 或 spawn `run_maintenance()`。
6. **同步归还 + 延迟 `reset`**
   - `PoolConnection::drop` 不得做 I/O、不得等待：坏连接直接丢弃；脏会话打标记，
     实际 `reset()` 推迟到下次 `acquire`。归还顺序必须是先入空闲队列、再释放许可。
7. **协议编解码不重写**
   - PostgreSQL 线协议与类型转换使用 `postgres-protocol` / `postgres-types`，只维护请求/响应状态机。
8. **不随意引入依赖**，不提交未经测试的行为变更，不跳过 lint。

## 架构总览

```
sql-ring（门面 / features）
  ├── sql-ring-core         池引擎、五个接口、Buffered、公平信号量、时钟抽象
  ├── sql-ring-compio       compio 适配：CompioIo / CompioClock / CompioConnector
  ├── sql-ring-postgres     PostgreSQL 驱动：PgClient / PgDriver / auth / row / error
  ├── sql-ring-testkit      测试替身：ManualClock / MockDriver / Duplex
  └── sql-ring              公开入口，重导出 core 并按 feature 重导出适配层与驱动
```

五个核心接口（位于 `sql-ring-core`）：

| 接口 | 职责 | 现成实现 |
|---|---|---|
| `Io` | 完成式读写，接收并归还 `BytesMut` | `CompioIo`、`Duplex` |
| `Clock` | `now()` 与运行时驱动的 `sleep` | `CompioClock`、`ManualClock` |
| `Connection` | `is_usable` / `needs_reset` / `ping` / `reset` / `close` | `PgClient<I>`、`MockConnection` |
| `Connector` | `host:port` → `Io`，是 TLS 的接入点 | `CompioConnector` |
| `Driver` | 组合配置、传输、时钟并创建连接 | `PgDriver<C, K>`、`MockDriver` |

设计取舍与失败模式详见 `docs/architecture.md`，变更架构语义时同步更新该文档。

## 代码规范

- **工具链**：Rust edition 2024，MSRV 1.85；使用 `AsyncFnOnce`、`impl Future` 等现有写法保持一致。
- **lint**：所有 crate 继承 `[lints] workspace = true`；Clippy pedantic 且 CI 使用 `-D warnings`。
- **文档**：每个 crate 保持 `#![warn(missing_docs)]`；新增公开项必须写 rustdoc。
  源码注释与 rustdoc 用英文；`README.md`、`docs/`、`AGENTS.md` 用中文。
- **注释风格**：解释“为什么”而不是复述代码；关键状态机/不变量用简短注释或 ASCII 图说明。
- **错误模型**：
  - 池错误与业务错误分层：`PoolError<E>`、`PooledError<E, T>`，`Pool::with` 不吞业务错误。
  - 驱动错误用 `thiserror` 定义枚举；区分可继续使用连接的服务端错误与必须毒化连接的致命错误
    （`PgError::is_fatal()`），池只依据 `Connection::is_usable()` 决定去留。
- **Panic 纪律**：可失败路径返回 `Result`；仅对内部不变量使用 `expect`，并写明不变量含义。
- **配置**：对外配置用 `builder()` + 校验 `build() -> Result<_, ConfigError>`，提供默认值与 getter。
- **API 设计**：优先复用现有模式（guard/Deref、`with(async |conn| ...)`、显式生命周期），避免破坏性改动。

## 构建与测试

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

测试原则：

- **确定性**：时间相关测试使用 `ManualClock` 并主动 `advance`，禁止 `sleep`。
- **不依赖真实数据库**：协议测试用 `Duplex` 内存双工 + 脚本化服务端（独立计算 MD5/SCRAM 校验）；
  池测试用 `MockDriver`；运行时适配层用真实 TCP 回环验证。
- **测试放置位置**：单元/配对测试放各 crate 的 `tests/` 目录；可运行示例放 `examples/`。
- **覆盖要求**：新功能/修复必须附带测试；协议或边界条件应覆盖失败路径（超时、取消、断链、关闭、脏事务）。
- **异步测试驱动**：可使用 `futures::executor::LocalPool`、`sql_ring_testkit::block_on` 或 compio 宏。

## 扩展指南

### 新增数据库（如 MySQL、SQLite）

1. 新建独立 crate `crates/sql-ring-<db>`，只依赖 `sql-ring-core` 与纯编解码/类型库；纳入 workspace。
2. 实现 `MyClient<I: Io>`（或对应的本地传输）并实现 `sql_ring_core::Connection`：
   健康检查、会话重置、优雅关闭。
3. 实现 `MyDriver<C: Connector, K: Clock>`，组合配置 + 传输 + 时钟，`connect()` 完成握手；
   错误类型区分致命错误与服务端错误。
4. 在门面 crate 增加 `<db>` feature 与 `pub use sql_ring_<db> as <db>;`，补 `Cargo.toml` 依赖与 docs.rs 元数据。
5. 复用 `Pool`、超时、淘汰、统计与测试时钟，**不要修改 `core`**；以 `sql-ring-postgres` 为模板。
6. 更新 `README.md`、`docs/architecture.md`、`sql-ring/src/lib.rs` 的 feature 表与示例。

### 新增运行时

实现 `Io`（转发完成式读写）、`Clock`（其 `sleep`）、`Connector` 三个适配器即可；
协议与池层无需改动。若平台缺少 io_uring，参照 `sql-ring-compio` 的跨平台实现方式
（Linux io_uring / Windows IOCP）做 target gating，保持跨平台可编译。

### TLS / 传输扩展

实现包装 TLS 的 `Io` 版 `Connector`；PG 的 `SSLRequest` 属于连接器/驱动握手边界，协议层不改。

## 文档维护

- 修改公开 API、配置默认值、feature 或错误语义时，同步更新：
  `README.md`、`docs/architecture.md`、相关 rustdoc 与示例（`crates/sql-ring/examples/`、
  `crates/sql-ring-testkit/examples/`）。
- 新增 ADR 或架构约束时更新 `docs/architecture.md`；若约束属于强制规则，同时更新本文件。

## 已知边界（不要误当作 bug 修复）

- TLS 尚未实现；`Connector` 已预留接入点。
- PostgreSQL 驱动不支持 `COPY`、`LISTEN/NOTIFY`、流水线与命名预处理语句（使用 unnamed statement，
  仅缓存参数类型）。
- `acquire` 不会重试业务查询：使用中连接失效由调用方重试，池在下次 acquire 时丢弃坏连接并重建。
- compio 适配在 Linux 走 io_uring、Windows 走 IOCP；池需留在拥有 ring 的线程（thread-per-core）。

## 完成定义（Definition of Done）

提交前逐项确认：

- [ ] 无任何 `unsafe`（包括 `.rs` 中的注释与文档注释）
- [ ] 依赖方向正确，未破坏 virtual workspace 与 feature 门控
- [ ] 未在 `core` 中引入 `Send` 约束、后台 `spawn` 或阻塞 I/O
- [ ] `cargo fmt --all --check` 通过
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` 通过
- [ ] `cargo test --workspace` 通过
- [ ] 新增公开项有英文 rustdoc，并补充/更新了确定性测试
- [ ] 行为或接口变化同步更新了 README / docs / 示例
