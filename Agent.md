# Agent.md — ring-orm 协作契约

> 本文件是 **AI agent 与本仓库人类贡献者共用的工作契约**。
> 动手写代码前，必须先读第 2、3、4、5 节。
> 任何改动如果让本文件失真（结构、命令、特性开关、现状），**在同一个提交里更新本文件**。

---

## 1. 项目速览

`ring-orm` 是一个 **构建在 compio 运行时之上的异步 ORM**：thread-per-core、完成式 IO（io_uring / IOCP），面向需要低延迟与线程亲和的高并发服务。

| 项目 | 现状 |
| --- | --- |
| 语言 / 版次 | Rust，`edition = "2024"`，workspace `resolver = "2"` |
| 工具链 | rustc / cargo **1.100.1**（已验证可用） |
| 异步运行时 | **compio 0.19.2**（`thread-per-core` + 完成式 IO） |
| 当前支持的数据库 | **PostgreSQL**（feature `postgresql`）、**MySQL**（feature `mysql`，目前只有协议层）与 **SQLite**（feature `sqlite`，目前只有数据库文件格式解析层）；均**默认关闭** |
| 规划中的数据库 | MariaDB |
| 代码组织 | cargo workspace：包名 `ring-orm` / `ring-orm-db` / `ring-orm-<driver>`，目录 `crates/*` |
| 默认 feature | **空**：不开驱动、不开 TLS、不开日志（`tracing`），全部由调用方显式选择 |
| 核心红线 | **代码中不允许出现 `unsafe`** |
| 错误库 | `thiserror` 2.0.21（库内不引入 `anyhow`） |
| 行解码 | `serde` 1.0.229（`derive`）；模型直接 `#[derive(serde::Deserialize)]`，核心在 `row.rs` 把 `RowView` 适配为 serde map |
| 日志门面 | `crates/db/src/log/`，始终编译；feature `tracing`（默认关闭，直接依赖 `tracing` 0.1.44）开启时转发到 `tracing` 并记录，关闭时所有入口为空操作 |

### 1.1 六条不可丢的产品目标

1. **类型安全** —— 能在编译期暴露的错误，绝不留到运行期；拒绝 `String` 满天飞的动态行。
2. **连接池** —— 池是一等公民，不是事后补的包装。
3. **心跳维护** —— 空闲连接的健康检查、坏连接剔除与重建，必须内置且可配置。
4. **local thread** —— 一切设计服从 thread-per-core：连接与池不跨线程漂移。
5. **详尽文档与测试** —— 文档含可运行示例；关键路径有测试，含真实数据库集成测试。
6. **易维护 + 易调用** —— 调用方三行代码可用；贡献者能按架构边界定位改动。

### 1.2 价值排序（冲突时的裁决顺序）

```
正确性 > 可维护性 > 调用方体验 > 性能 > 代码量
```

不要为了少写几行代码牺牲前两项。也不要为了"炫技"引入宏或 trait 魔法——**可读性优先于抽象层次**。

---

## 2. 仓库现状（2026-12-31 更新，务必读完）

当前仓库处于 **协议层实现阶段**：PostgreSQL 与 MySQL 的手写 sans-io 协议层已落地，
SQLite 的数据库文件格式解析层已落地；连接、连接池与 ORM 体系尚未实现。
请以实际代码和 `docs/design/` 为准，不要假设已有实现。

### 2.1 已存在的文件与目录

| 路径 | 实际内容 |
| --- | --- |
| `Cargo.toml` | 根包 `ring-orm`（门面）+ workspace 根；驱动 feature、TLS feature 与日志 feature 转发；`default = []`；`[workspace.dependencies]` 统一锁定 `compio`（`default-features = false`）、`thiserror`、`serde`（`derive`）与 `tracing`（`default-features = false`，仅 `std`） |
| `src/lib.rs` | 门面：`#![forbid(unsafe_code)]`，重导出 `Error`/`Result` 与 `log` 日志门面，按 feature 重导出 `postgresql` / `mysql` / `sqlite` 驱动 |
| `crates/db/` | **核心层**骨架，包名 `ring-orm-db`：`src/lib.rs`（架构说明 + TLS 互斥保护）、`src/error.rs`（统一 `Error` 枚举）、`src/traits.rs`（`Driver` / `Connection` / `Executor` / `Transaction`：闭包式事务、`Connection` / `Transaction` 的 `get_mut_executor`、`Executor<'a>` 实现给连接 / 事务引用与 `fetch_cursor` 底层入口）、`src/row.rs`（`RowView` / `ValueRef` + serde 行反序列化适配，`Deserialize` / `DeserializeOwned` 来自 serde）、`src/stream.rs`（`RowCursor` / 核心 `FetchStream<Cursor, R>` / `CollectRows`，`map` 在正常与错误路径关闭游标）、`src/log/`（始终编译的日志门面：feature `tracing` 开启时转发到 `tracing`，关闭时为空操作；提供 trace / debug / info / warn / error 等级方法，以及连接池、心跳、主从、事务与 SQL 的结构化事件入口，不记录凭据与 SQL 参数值）、`tests/traits.rs`（事务提交 / 回滚 / 错误）、`tests/executor.rs`（`fetch_all` / `fetch_one` / `fetch_stream` / `map` / 游标关闭，含共享 mock `tests/support/`）与 `tests/log.rs`（默认 feature 下验证入口可调用，feature `tracing` 下验证事件目标 / 级别 / 字段）；连接池、连接实现与行缓冲具体类型尚未实现 |
| `crates/postgresql/` | 包名 `ring-orm-postgresql`：`src/lib.rs`（驱动入口、重导出）、`src/proto/`（手写、sans-io、零拷贝的 PostgreSQL v3 协议层）、`tests/protocol.rs`（协议集成测试）；连接/类型/方言待实现 |
| `crates/mysql/` | 包名 `ring-orm-mysql`：`src/lib.rs`、`src/proto/`（手写、sans-io、零拷贝的 MySQL 协议层）、`tests/`（协议集成测试）；连接/类型/方言待实现 |
| `crates/sqlite/` | 包名 `ring-orm-sqlite`：`src/lib.rs`（`#![forbid(unsafe_code)]`）、`src/proto/`（手写、sans-io、零拷贝的 SQLite 数据库文件格式解析层：头、varint、B-tree 页/单元、溢出页、记录）、`tests/`（格式解析测试与真实 1 KiB 数据库夹具）；纯 Rust 引擎/VFS/连接/类型/方言待实现 |
| `docs/design/` | 当前设计文档（连接池、协议层、Model / Query 宏、schema 同步等）；与本文冲突时以设计文档为准 |
| `.github/workflows/ci.yml` | CI：格式检查、clippy、workspace 测试与 `unsafe` 文本审计 |
| `.gitignore` | 忽略 `target`、构建/编辑器产物与 `/Cargo.lock`；`Cargo.lock` 当前仍被 Git 跟踪 |
| `Cargo.lock` | 当前存在且被 Git 跟踪 |
| `LICENSE` | 许可证文件 |
| `Agent.md` | 本文件 |

> 旧 `crates/sql-ring*` 与 `docs/architecture.md` 已删除；当前设计文档只有 `docs/design/`。

### 2.2 ✅ 构建已修复（原阻塞项，已解决）

原先 `members` 声明了 `crates/db` 而目录不存在，任何 cargo 命令都失败。已按**方案 A**修复：

- 新建 `crates/db`（核心层，包名 `ring-orm-db`）：`#![forbid(unsafe_code)]`、crate 级架构文档、`error` 模块。
- `crates/postgresql`（包名 `ring-orm-postgresql`）改为依赖核心层，驱动骨架只重导出核心错误。
- 根 crate 成为真正的门面：重导出 + feature 聚合，`default = []`。
- 三个 `cargo new` 的 `add()` 占位实现已全部删除。
- 包名统一加 `ring-orm-` 前缀，避免与 crates.io 上的通用名冲突。

已实测通过（2026-12-13）：

| 校验 | 结果 |
| --- | --- |
| `cargo build --workspace --all-targets` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test --workspace` | 0 单测 + **2 个 doctest** 通过 |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo build -p ring-orm`（默认） | exit 0，依赖树里**没有**驱动 |
| `cargo build -p ring-orm --features postgresql` / `,rustls` / `,native-tls` | 全部 exit 0 |
| `cargo build -p ring-orm-db --features rustls` / `--features native-tls` | exit 0 / exit 0 |
| `cargo build -p ring-orm-db --features 'native-tls,rustls'` | **exit 101**（互斥保护生效，符合预期） |

⚠️ 基线**仍无连接/查询能力**：PostgreSQL 与 MySQL 的手写协议层已经可用，但连接状态机、
认证算法、类型映射、方言与连接池尚未实现，不要把"测试通过"当作数据库功能可用。

2026-12-27 追加（MySQL 协议层落地于 `crates/mysql`）：

- `cargo fmt --all -- --check`：exit 0
- `cargo clippy --workspace --all-targets -- -D warnings`：exit 0
- `cargo test --workspace`：通过（含 MySQL 协议层集成测试与文档测试）
- `cargo check -p ring-orm --features mysql` / `--features mysql,rustls`：exit 0 / exit 0

2026-12-31 追加（SQLite 文件格式解析层落地于 `crates/sqlite`）：

- `cargo fmt --all -- --check`：exit 0
- `cargo clippy --workspace --all-targets -- -D warnings`：exit 0
- `cargo test -p ring-orm-sqlite`：29 个测试通过（含 3 个 doctest）
- `cargo test --workspace`：通过
- `cargo check -p ring-orm --features sqlite` / `--features sqlite,rustls` / `--features sqlite,native-tls`：exit 0 / exit 0 / exit 0

2027-01-01 追加（核心 trait 初版落地于 `crates/db/src/traits.rs`）：

- `cargo test -p ring-orm-db`：通过（含 mock driver 实现 `Driver` / `Connection` / `Executor` / `Transaction` 的测试）
- `cargo clippy -p ring-orm-db --all-targets -- -D warnings`：exit 0

2027-01-01 追加（闭包式事务 `Connection::begin_transaction` 与 `Executor<T>` 方法级生命周期落地于
`crates/db/src/traits.rs`）：

- `cargo fmt --all -- --check`：exit 0
- `cargo clippy --workspace --all-targets -- -D warnings`：exit 0
- `cargo test --workspace`：通过（`ring-orm-db` 新增 6 个事务测试：提交、回滚、自定义错误、
  begin / commit / rollback 失败传播）

2027-01-02 追加（`Executor<'a>`、`fetch_all` / `fetch_one` / `fetch_stream` 与核心结果流落地于
`crates/db`）：

- `cargo fmt --all -- --check`：exit 0
- `cargo clippy --workspace --all-targets -- -D warnings`：exit 0
- `cargo test --workspace`：通过（`ring-orm-db` 新增 8 个 executor / stream 测试：`fetch_all`、
  `fetch_one`、`fetch_stream`、`map`、`abort`、解码失败与游标关闭）
- 新增 `Transaction::get_mut_executor` 后复验：`cargo test -p ring-orm-db` 通过（事务测试 7 个，
  含连续执行多条查询）、`cargo clippy -p ring-orm-db --all-targets -- -D warnings` exit 0

2027-01-02 追加（行解码改用 serde，`crates/db/src/row.rs` 提供 `RowView` → serde map 适配）：

- `Cargo.toml` / `crates/db/Cargo.toml`：新增 `serde` 1.0.229（`derive`）workspace 依赖与 db 直接依赖
- `cargo fmt --all -- --check`：exit 0
- `cargo clippy --workspace --all-targets -- -D warnings`：exit 0
- `cargo test --workspace -j 1`：通过（8 个 executor / stream + 7 个事务测试 + 1 个 row serde
  单元测试；`MockModel` 改用 `#[derive(serde::Deserialize)]`；默认并行链接在本机曾因
  `mspdbcore.dll` 资源限制失败，单作业通过）

2027-01-02 追加（日志门面 `crates/db/src/log/` 落地，feature `tracing` 默认关闭）：

- `Cargo.toml`：新增 `tracing 0.1.44` workspace 依赖（关闭默认 feature，只启用 `std`）；
  门面新增 `tracing` feature 并转发到核心层与各驱动
- `crates/db/Cargo.toml`：`tracing = { workspace = true, optional = true }`、`tracing = ["dep:tracing"]`；
  三个驱动只转发 `tracing = ["ring-orm-db/tracing"]`
- `crates/db/src/log/`：**始终编译**的日志门面；开启 feature 时转发到 `tracing`，关闭时不引入
  直接 `tracing` 依赖，所有入口为空操作（参数不格式化、不产生事件）
  - 等级方法：`trace` / `debug` / `info` / `warn` / `error`
  - 结构化事件：`pool`（acquire / release / create / close / timeout / exhausted / create_failed）、
    `heartbeat`（start / success / failure）、`replica`（`Role` + selected / switched / failed）、
    `transaction`（begin / commit / rollback / savepoint）、`sql`（start / complete / fail）
- `cargo fmt --all -- --check`：exit 0
- `cargo clippy --workspace --all-targets -- -D warnings` / `--features tracing`：exit 0 / exit 0
- `cargo test --workspace`：通过（默认 feature 下 `tests/log.rs` 的 1 个可调用性测试与 `log` 模块
  doctest 均运行）
- `cargo test --workspace --features tracing`：通过（`tests/log.rs` 在 `tracing` 下共 7 个测试：
  1 个等级方法测试 + 6 个结构化事件 / 耗时测试）

### 2.3 其他缺口（按需要认领，勿默默忽略）

- 根目录当前没有 `README.md`；也没有 `rust-toolchain.toml`、`rustfmt.toml`。`LICENSE` 与 `.github/workflows/ci.yml` 已存在。
- `Cargo.toml` 缺少 `license`、`repository` 字段（发布 crates.io 前必须补；`description` 已补）。
- `Cargo.lock` 已写入 `.gitignore`，但当前仍被 Git 跟踪；是否取消跟踪待定。本仓库是供他人依赖的库，实际依赖版本应由使用方各自的 lock 决定。
- 连接池、心跳、连接实现、方言 trait **尚未实现**；`ring-orm-db` 目前有 `src/lib.rs`、`src/error.rs`、`src/traits.rs`、`src/row.rs`、`src/stream.rs` 与 `src/log/`（核心 trait、行视图 / serde 解码、结果流骨架与日志门面）。
- SQLite 目前只有数据库文件格式解析层：纯 Rust SQL 引擎、VFS、同步执行适配、B-tree 遍历/溢出页链装配、WAL 解析、类型映射、方言与连接均未实现。
- 包名已统一为 `ring-orm` / `ring-orm-db` / `ring-orm-postgresql` / `ring-orm-mysql` / `ring-orm-sqlite`；**新增驱动照此命名**，不再讨论改名。

### 2.4 Git 状态

- 分支 `main`，已有提交，已配置 remote `origin`。

---

## 3. 架构与依赖方向

### 3.1 crate 布局

| 路径 | 包名 | 职责 | 允许依赖 |
| --- | --- | --- | --- |
| `src/` | `ring-orm` | **门面**：重导出、`Database`/`Pool` 入口、feature 开关聚合 | `ring-orm-db` + 各驱动（feature 门控） |
| `crates/db` | `ring-orm-db` | **核心层**：连接/语句/行/值的抽象、trait 定义、连接池、心跳、错误、方言接口、日志门面 | 仅 `compio`、`thiserror`、`serde`、`tracing`（可选 feature）、`bytes` 等基础设施 |
| `crates/postgresql` | `ring-orm-postgresql` | **PostgreSQL 驱动**：协议层已实现，连接/类型/方言待实现 | `ring-orm-db` + `compio` |
| `crates/mysql` | `ring-orm-mysql` | **MySQL / MariaDB 驱动**：协议层已实现，连接/类型/方言待实现 | `ring-orm-db` + `compio` |
| `crates/sqlite` | `ring-orm-sqlite` | **SQLite 驱动**：文件格式解析层已实现，引擎/VFS/连接待实现 | `ring-orm-db` + `compio` |

### 3.2 依赖方向（硬规则，评审时逐条核对）

```
ring-orm              ──> ring-orm-db               ✅ 门面依赖核心层
ring-orm              ──> ring-orm-postgresql       ✅ 门面依赖驱动（feature 门控）
ring-orm              ──> ring-orm-mysql            ✅ 门面依赖驱动（feature 门控）
ring-orm              ──> ring-orm-sqlite           ✅ 门面依赖驱动（feature 门控）
ring-orm-postgresql   ──> ring-orm-db               ✅ 驱动依赖核心层
ring-orm-mysql        ──> ring-orm-db               ✅ 驱动依赖核心层
ring-orm-sqlite       ──> ring-orm-db               ✅ 驱动依赖核心层
ring-orm-db           ──> compio, thiserror, serde  ✅ 核心层只依赖基础设施

ring-orm-db           ──> ring-orm-postgresql       ❌ 绝对禁止
ring-orm-db           ──> ring-orm-mysql            ❌ 绝对禁止
ring-orm-db           ──> ring-orm-sqlite           ❌ 绝对禁止
ring-orm-postgresql   ──> ring-orm-mysql            ❌ 绝对禁止
ring-orm-postgresql   ──> ring-orm-sqlite           ❌ 绝对禁止
ring-orm-mysql        ──> ring-orm-postgresql       ❌ 绝对禁止
ring-orm-mysql        ──> ring-orm-sqlite           ❌ 绝对禁止
ring-orm-sqlite       ──> ring-orm-postgresql       ❌ 绝对禁止
ring-orm-sqlite       ──> ring-orm-mysql            ❌ 绝对禁止
ring-orm-postgresql   ──> ring-orm                  ❌ 绝对禁止（反向依赖门面）
ring-orm-mysql        ──> ring-orm                  ❌ 绝对禁止（反向依赖门面）
ring-orm-sqlite       ──> ring-orm                  ❌ 绝对禁止（反向依赖门面）
```

- **核心层不认识任何具体数据库。** 如果 `ring-orm-db` 里出现 `Postgres` / `MySql` 字样，设计已经错了。
- 驱动之间零耦合；跨库能力（如"统一迁移"）放在门面层或独立 crate，不要塞进驱动。
- 出现循环依赖 → 停止实现，先调整模块/抽象，不要把 trait 塞进某个具体驱动里绕过。

### 3.3 `ring-orm-db` 内部模块建议划分（尚未实现）

| 模块 | 内容 | 红线 |
| --- | --- | --- |
| `pool` | 池、获取/归还、空闲队列、健康检查调度 | 不得出现 SQL |
| `conn` | 连接对象、连接状态机、事务句柄 | 不得出现数据库方言细节 |
| `proto` | **驱动无关**的帧/消息骨架（若可抽象） | 具体数据库协议留在驱动 crate |
| `dialect` | `Dialect` trait：占位符、引号、分页、类型名 | 不得引用具体驱动类型 |
| `value` | `Value`、`Type`、`Row`、`Column`、`Nullable` 语义 | 不得 panic |
| `query` | 参数化查询构造、`Query`/`ToSql` 抽象 | 不得字符串拼接 |
| `error` | `Error` 枚举（`thiserror`），`Result<T>` 别名 | 单一错误类型，禁止多套并存 |
| `log` | 日志门面（`tracing` 的包装）：等级方法与结构化事件入口（已实现，见 5.7） | 始终编译；关闭 feature 时为空操作且不依赖 `tracing`；不得记录凭据与 SQL 参数值 |
| `testutil`（`cfg(test)` 或特性门控） | 假时钟、临时 schema、连接夹具 | 不得污染生产依赖 |

单文件建议不超过 **400 行**；超出即按职责拆分，而不是继续堆函数。

---

## 4. 开发红线（不可协商）

### R1. 禁止 `unsafe`

每个 crate 的根文件第一行必须有：

```rust
// lib.rs 顶部
#![forbid(unsafe_code)]
```

- 使用 `forbid` 而非 `deny`：**不允许任何后继的 `allow` 覆盖**。
- 不接受的理由：「为了零拷贝」「为了绕借用检查」「上游也是这么写的」「就一小段」。
- 真的需要时（例如接一个新 socket 抽象）：改为**安全抽象**、换 API、或到上游提 issue。**不要自己开洞。**
- 提交前自查：仓库根执行

  ```bash
  git grep -n --untracked "unsafe" -- '*.rs'
  ```

  只允许匹配到注释、文档与 `forbid(unsafe_code)` 这几行。
  （必须带 `--untracked`：新创建但尚未 `git add` 的 `.rs` 文件默认不会被 `git grep` 搜索到。）

### R2. 库代码不 panic

- 禁止 `unwrap()` / `expect()` / `panic!()` / `unreachable!()` / `todo!()` 出现在非测试代码。
- 禁止用索引访问（`v[i]`）而是 `get()`；该用 `checked_*` 的整数运算就用。
- 允许例外：`#[cfg(test)]` 模块、`examples/`、文档示例。
- 如果某处"逻辑上不可能失败"，返回错误并附上可诊断的信息，**不要用 `unreachable!()` 表态**。

### R3. 不在异步路径上阻塞

- 禁止 `std::thread::sleep`、阻塞式 `std::net`、同步文件 IO。
- 等待用 `compio::time::sleep` / `compio::time::timeout`。
- 必须做 CPU 密集工作 → `compio::runtime::spawn_blocking`，并在文档里说明代价。

### R4. 不拼接 SQL

- 所有用户输入走参数绑定。字符串拼 SQL 属于安全缺陷（注入）与性能缺陷（计划缓存失效），**评审直接打回**。
- 标识符（表名/列名）无法参数化，必须走白名单 + 正确引用（见 `dialect`）。

### R5. 不引入 tokio 生态的假设

- 不依赖任何要求 `Send + 'static` 的运行时；不引入 `tokio-postgres`、`sqlx` 等把 tokio 当默认前提的实现。
- 公开 API 不因为"方便"而给 trait 加 `Send + Sync` 约束——那会把 thread-per-core 的模型毁掉（见 5.1）。

### R6. 改动聚焦

- 一次提交只做一件事。不顺手重排无关代码、不改无关格式、不升级无关依赖。
- 不做大规模"重写式"重构，除非单独提案并说明迁移路径。

---

## 5. compio 语义（最容易写错的地方）

> 以下结论基于 compio **0.19.2** 的实际文档，升级版本后重新核对。

### 5.1 thread-per-core：默认一切 `!Send`

compio 是 **thread-per-core** 运行时：每个 OS 线程一个 `Runtime`，IO 完成事件由该线程的 driver 处理，任务不跨线程迁移。

由此推出**必须遵守**的写法：

| 场景 | 正确 | 错误 |
| --- | --- | --- |
| 共享状态 | `Rc<RefCell<T>>` / `Rc<Cell<T>>` | `Arc<Mutex<T>>`（无谓开销 + 暗示可跨线程） |
| 连接归属 | 连接绑定创建它的线程 | 把连接放进 `Arc` 后丢给线程池 |
| 任务派生 | `compio::runtime::spawn`（签名 `F: Future + 'static`，**不要求 `Send`**） | 假设 `spawn` 需要 `Send`，进而给全链路加 `Send` |
| 每线程资源 | `thread_local!` + `Rc` | `static` 全局池（跨线程共享，语义错误） |

调用方需要多核并发时，正确姿势是：**每线程建一个 `Runtime` + 一个池**，用 `compio::dispatcher`（需启用 `dispatcher` feature）分发；而不是共享一个池。

### 5.2 完成式 IO：buffer 是**按值传进去、再还回来**的

这是从 tokio 迁过来最容易翻车的一点。compio 的读写不接收 `&mut [u8]`，而是**吃掉一个 buffer** 并在结果里还给你：

```rust
use compio::buf::BufResult;
use compio::io::AsyncRead;

// read: 传入 buffer 所有权，返回 (读到的字节数, buffer)
let BufResult(result, buf) = stream.read(Vec::with_capacity(8192)).await;
let n = result?;          // 错误类型是 io::Error
let data = &buf[..n];     // buf 仍是我们的
```

据此的设计约束：

- **协议解析器**应按「累积 buffer + 状态机」写，而不是「先读到栈上固定数组」。用 `Vec<u8>` / `BytesMut`（`bytes` feature 已启用）承载。
- 需要复用缓冲时用 `IoBufMut::ensure_init()` / `buf_capacity()` / `reserve()`，**不要自己算裸指针**（`buf_mut_ptr()` 是 `unsafe` 入口，R1 直接禁止）。
- 不要 `split()` 后把两半跨任务共享：未启用 `sync` feature 时，两半不提供内部同步。
- 语义上"半包/粘包"是常态：**永远假设一次 `read` 只给你一部分**，循环直到凑够协议头声明的长度。

### 5.3 超时与取消

- 单次操作超时：`compio::time::timeout(dur, fut)`（`time` feature 已启用）。
- 需要协作式取消：`compio::runtime::CancelToken` + `WithCancel`。
- **每个可能长期挂起的 await 都必须有超时或取消路径**：连接建立、查询执行、池获取、心跳探测，一个都不能少。

### 5.4 Cargo feature 现状（与建议，当前未收敛）

| feature | 现状 | 说明 |
| --- | --- | --- |
| `runtime`、`io-uring` | ✅ **显式列出** | `compio` 以 `default-features = false` 引入，原默认值必须显式写回，否则拿不到运行时与后端 |
| `io`、`net`、`time` | ✅ 已启用 | 驱动所需的最小集合 |
| `bytes`、`bumpalo` | ✅ 已启用 | `bytes` 推荐用于缓冲；`bumpalo` 按需使用，别为它专门设计 |
| `native-tls` / `rustls` | ⚠️ **可选、互斥** | 由 `ring-orm-db` 收口，默认都不开；同时启用触发 `compile_error!`（见 5.6） |
| `macros` | ❌ **未启用** | `#[compio::main]`、`#[compio::test]` **当前不可用**。示例要用就先加 `macros` feature，否则用 `Runtime::new()?.block_on(...)` |
| `fs` | ❌ 未启用 | 只有实现文件相关功能时才加 |
| `dispatcher` | ❌ 未启用 | 多线程分发需要时再加 |

不加任何 feature 也能用的入口写法：

```rust
fn main() -> std::io::Result<()> {
    compio::runtime::Runtime::new()?.block_on(async {
        // ...
        Ok(())
    })
}
```

### 5.5 运行时入口

- 库内**不创建 Runtime**：不要 `Runtime::new()` 写进库路径，也不要搞全局单例运行时。
- Runtime 由调用方创建并 `block_on`；库只提供 `async fn` 与对象。
- 文档必须给出这种调用方视角的最小示例。

### 5.6 TLS 后端约定（已落地）

TLS 能力**只由 `ring-orm-db` 的 feature 定义**，驱动与门面只做转发，不允许另起名字：

| 层 | 写法 |
| --- | --- |
| `ring-orm-db`（`crates/db`） | `native-tls = ["compio/native-tls"]`、`rustls = ["compio/rustls"]` |
| `ring-orm-postgresql`（`crates/postgresql`） | `native-tls = ["ring-orm-db/native-tls", "compio/native-tls"]`、`rustls = ["ring-orm-db/rustls", "compio/rustls"]` |
| `ring-orm-mysql`（`crates/mysql`） | `native-tls = ["ring-orm-db/native-tls", "compio/native-tls"]`、`rustls = ["ring-orm-db/rustls", "compio/rustls"]` |
| `ring-orm-sqlite`（`crates/sqlite`） | `native-tls = ["ring-orm-db/native-tls", "compio/native-tls"]`、`rustls = ["ring-orm-db/rustls", "compio/rustls"]`（SQLite 不使用 TLS，仅转发同名 feature） |
| `ring-orm`（门面） | `native-tls = ["ring-orm-db/native-tls", "ring-orm-postgresql?/native-tls", "ring-orm-mysql?/native-tls", "ring-orm-sqlite?/native-tls"]`、`rustls = ["ring-orm-db/rustls", "ring-orm-postgresql?/rustls", "ring-orm-mysql?/rustls", "ring-orm-sqlite?/rustls"]` |

- **驱动与 TLS 全部默认关闭**：门面 `default = []`。既要驱动又要 TLS 时写成 `--features postgresql,rustls`；生产环境建议 `rustls`（纯 Rust、无系统库依赖）。
- **互斥由编译期保证**：`db/src/lib.rs` 里的 `cfg(all(native-tls, rustls))` + `compile_error!`，同时启用直接构建失败。
- 因此 **`--all-features` 在本仓库不可用**（它必然同时打开两者）。需要覆盖组合时用
  `--no-default-features --features rustls` / `--features native-tls`，或 `cargo hack --feature-powerset` 并排除该组合。
- 新增驱动必须转发**同名**的两个 feature（见 8.2 第 3 条），否则调用方的 TLS 选择会静默失效。

### 5.7 日志 feature 约定（已落地）

日志门面（`crates/db/src/log/`）**始终编译**；日志能力开关只由 `ring-orm-db` 的 `tracing` feature
定义，驱动与门面只做转发：

| 层 | 写法 |
| --- | --- |
| `ring-orm-db`（`crates/db`） | `tracing = ["dep:tracing"]`；`src/log/` 入口始终存在，内部按 feature 转发到 `tracing` 或空操作 |
| `ring-orm-postgresql` / `ring-orm-mysql` / `ring-orm-sqlite` | `tracing = ["ring-orm-db/tracing"]` |
| `ring-orm`（门面） | `tracing = ["ring-orm-db/tracing", "ring-orm-postgresql?/tracing", "ring-orm-mysql?/tracing", "ring-orm-sqlite?/tracing"]` |

- 默认关闭（`default = []`）。开启：`cargo build -p ring-orm --features tracing`。关闭时调用
  `ring_orm::log::info(...)` 等入口**编译通过且无事发生**，调用方不需要 `#[cfg]`。
- 入口：`ring_orm::log`（门面重导出）或 `ring_orm_db::log`。等级方法为 `trace` / `debug` /
  `info` / `warn` / `error`；结构化事件为 `pool` / `heartbeat` / `replica` / `transaction` /
  `sql`。target 为 `ring_orm::<组件>`（等级方法为 `ring_orm`）；结构化事件常规路径 `DEBUG`、
  失败 / 超时 `WARN`、主从切换 `INFO`（设计文档中仍标 ❓，调整时同步模块文档与测试）。
- 不记录密码 / 凭据；SQL 只记录文本、不记录参数值；主从地址由调用方脱敏。
- 目前只转发到 `tracing` crate，不支持 `log` crate（设计文档待确认项）。

---

## 6. 类型安全 API 准则

### 6.1 让错误在编译期暴露

- 有界取值用 `enum` / newtype，不用 `String` 或裸 `i32` 约定。
- 行数据用 **泛型 + serde `Deserialize` / `DeserializeOwned`**，不要返回 `HashMap<String, Value>` 让调用方自己 `match`。
- 可空性显式：SQL `NULL` 映射到 `Option<T>`，非空列映射到 `T`；映射失败是**类型错误**而非静默 `None`。

### 6.2 newtype 化关键概念

```rust
pub struct Row;                // 而不是裸 Vec<Value>
pub struct Oid(u32);           // 而不是裸 u32
pub struct TableName(String);  // 需要校验/引用，不裸传 String
```

### 6.3 API 形状

- 参数化：`query("SELECT ... WHERE id = $1").bind(id)`，占位符语法由 `dialect` 决定，**调用方不写方言相关字符串**。
- `bind` 接受 `impl ToSql`（或等价抽象），不暴露内部 `Value` 编码细节。
- 链式 builder 的终点返回 `impl Future<Output = Result<T>>`，不返回 `Self` 让用户漏写 `await`。
- **公开 trait 保持最小**：宁可多一个具体 `async fn`，也不要为"未来"留一堆空 trait 方法。

### 6.4 错误类型

- 单一 `Error` 枚举（`thiserror`），变体按**调用方可决策**的粒度划分：连接失败 / 超时 / 协议错误 / 类型不匹配 / 池耗尽 / 数据库返回错误（带 code）。
- 保留 `#[source]` 链；不要把所有错误压成 `String`。
- 不吞错误：内部重试要记录原因；池剔除坏连接要能解释为什么坏。

---

## 7. 连接池与心跳（核心层契约）

> 以下是**必须实现的目标契约**，不是既有代码描述。实现前先写测试，再写实现。

### 7.1 连接状态机

| 状态 | 含义 | 合法迁移 |
| --- | --- | --- |
| `Idle` | 在池中可复用 | → `InUse`、→ `Validating`、→ `Closed`（寿命/空闲超限） |
| `InUse` | 已借给调用方 | → `Idle`（正常归还）、→ `Broken`（检测到 IO 错误） |
| `Validating` | 心跳/借用前健康检查中 | → `Idle`、→ `Broken` |
| `Broken` | 已知不可用 | → `Closed` |
| `Closed` | 已终止 | 终态，不可复用 |

规则：

- **任何迁移都必须有对应测试**（含非法迁移被拒绝的测试）。
- 借出前若 `Idle` 超过 `validate_after` 阈值 → 先探测（复用同一套心跳逻辑）。

### 7.2 不变量（写成测试，逐条对应）

1. 池永不把同一连接同时交给两个借用者。
2. `max_size` 是硬上限；超出时获取方等待，直到 `acquire_timeout` 报错（错误可区分）。
3. `min_idle` 以下时后台补足，但**补足不得忙等**——用定时器 + 事件唤醒。
4. 心跳失败 → 连接立即离开可用集合且绝不回流。
5. 连接归还时若 `max_lifetime` 已过 → 直接关闭，不回池。
6. 池 Drop 后，所有 `acquire` 返回明确错误，不 panic、不永久挂起。

### 7.3 心跳维护

- 心跳是**定时任务**（`compio::time::interval`）+ **借用前探测** 两层，不是只靠前者。
- 探测用数据库最轻的往返（PostgreSQL：`SELECT 1`；其他库同理），带超时。
- 配置项至少包括：`heartbeat_interval`、`heartbeat_timeout`、`max_lifetime`、`idle_timeout`、`validate_after`、`min_idle`、`max_size`、`acquire_timeout`。
- 所有时间参数以 `Duration` 出现在公开 API 中。
- **不在库内替调用方拍默认值**：默认值要在文档里说明依据（例如"略小于常见中间件的空闲断连时间"），并允许全量覆盖。

### 7.4 借用/归还的实现难点（提前设计，别硬写）

`Drop` 里不能 `await`，因此「连接守卫 drop 时自动归还」不能直连异步归还路径。推荐形态：

- 守卫 `Drop` → 把连接（或状态）推进无锁/`RefCell` 的归还队列并记账；
- 池内部由 `await` 点消费队列、跑健康检查、唤醒等待者。

无论采用哪种方案，**必须在文档里写清**：意外落地的守卫（panic / 提前 return）走哪条路径，连接是被关闭还是被回收。

---

## 8. 多数据库扩展规则

### 8.1 方言集中隔离

所有与具体数据库相关的差异，只能出现在两处：**驱动的 `dialect` 实现**与**驱动的协议层**。

| 差异点 | 必须由 `Dialect` 抽象承担 |
| --- | --- |
| 占位符 | `$1` / `?` / `:name` |
| 标识符引用 | `"col"` / `` `col` `` / `[col]` |
| 分页 | `LIMIT n OFFSET m` / `TOP n` / `LIMIT m, n` |
| `RETURNING` | 支持 / 不支持 → API 层要能表达"不支持" |
| 类型映射 | `Oid` / 类型名 / SQLite 动态类型 |
| 事务隔离级别语法 | 各自表述 |
| 错误码 | SQLSTATE / MySQL error number |

**API 层绝不出现方言字符串。** 若调用方必须写 `RETURNING` 才能拿到自增 ID，说明抽象漏了。

### 8.2 新驱动接入 checklist

1. 建 `crates/<db>`，包名 `ring-orm-<db>`（与 `ring-orm-postgresql` 保持一致），依赖 `ring-orm-db` + `compio`，根文件 `#![forbid(unsafe_code)]`。
2. 实现 `ring-orm-db` 中全部必需 trait（连接、语句、行/值、`Dialect`、错误映射）。
3. 在门面 crate 加 `#[cfg(feature = "<db>")]` 重导出与 `Database` 实现，**默认不开启**（门面 `default = []` 保持不变）；
   并转发**同名**的 `native-tls` / `rustls` 两个 feature（照抄 `crates/postgresql/Cargo.toml`，见 5.6）。
4. 补：协议编解码单元测试（不连库）、类型映射测试矩阵、集成测试（连库，env 门控）。
5. 补：crate 级 `//!` 文档 + 一个 `examples/` 最小示例（可 `no_run`）。
6. 更新本文件 3.1 / 3.2 表格与第 1 节的「支持」矩阵。
7. 若该库在某特性上不如已有库（如无 `RETURNING`），**记录能力矩阵**，不要用"假装支持"掩盖。

---

## 9. 文档与测试要求

### 9.1 文档分级

| 位置 | 要求 |
| --- | --- |
| crate 根 | `//!` 概述 + 设计取舍 + **最小可运行示例** |
| 每个公开 `struct`/`enum`/`trait`/`fn` | `///` 一句话用途 + 参数/返回值语义 |
| 可能失败的函数 | `# Errors` 段落列出错误变体与触发条件 |
| 可能 panic 的函数 | `# Panics` 段落——**目标是这一节不存在** |
| 并发/线程语义 | `# Threading` 或正文中明确「必须与创建它的 Runtime 同线程」 |
| 模块 | 说明该模块在架构中的位置与**不该放什么** |

文档示例要能跑；不能跑的（需真实数据库）用 `no_run` 并说明原因，或按 9.2 门控。

### 9.2 集成测试：用环境变量门控，不要 `#[ignore]` 沉默

- 需要真实数据库的测试，读取 `RING_ORM_TEST_POSTGRES_URL`（未来：`..._MYSQL_URL`、`..._SQLITE_PATH`）。
- 变量缺失 → **打印原因并 `return`（视为跳过）**，同时用一个纯逻辑测试保证辅助代码本身被覆盖。
- 不要用 `#[ignore]` 当"跳过"：那会让 CI 永远绿灯而实际从未验证。
- 每个测试自己建 schema / 临时表，用唯一后缀隔离，结束时清理；**不依赖执行顺序**。

示例骨架：

```rust
fn pg_url() -> Option<String> {
    match std::env::var("RING_ORM_TEST_POSTGRES_URL") {
        Ok(url) if !url.is_empty() => Some(url),
        _ => {
            eprintln!("skip: RING_ORM_TEST_POSTGRES_URL 未设置");
            None
        }
    }
}
```

### 9.3 测试分层

| 层 | 位置 | 内容 | 依赖 |
| --- | --- | --- | --- |
| 单元 | 各 crate `#[cfg(test)]` | 协议编解码、类型转换、状态机、池不变量（假时钟） | 无 |
| 集成 | `crates/*/tests/` | 真连数据库的 CRUD、事务、错误映射 | 环境变量门控 |
| 文档 | `///` 示例 | API 用法（`no_run` 为主） | 无 |

- 与时间相关的逻辑（心跳、寿命、超时）**必须可注入时钟**，测试里用假时钟推进，**不要 `sleep(2s)`**。
- 每个 bug 修复都要附一个能复现它的测试；修复后先看测试是否由红转绿。
- 并发/池相关修复要给出「多次运行仍稳定」的验证方式（如循环 100 次）。

### 9.4 提交前的验证组合

见第 10 节命令表。**"我本地跑通了"不算证据：把命令与结果贴进 PR 描述。**

---

## 10. 常用命令

> ℹ️ 默认 feature 为**空**：直接 `cargo build -p ring-orm` 不会编译任何驱动。
> 要构建驱动代码，请带 `--features postgresql` 或 `--features mysql`（或直接 `--workspace`，它会构建全部成员）。

| 目的 | 命令 |
| --- | --- |
| 构建 | `cargo build --workspace --all-targets` |
| 测试 | `cargo test --workspace` |
| 只跑集成测试 | `cargo test --workspace --tests -- --nocapture` |
| 格式检查 | `cargo fmt --all -- --check` |
| 格式修复 | `cargo fmt --all` |
| Lint（零容忍） | `cargo clippy --workspace --all-targets -- -D warnings` |
| 文档 | `cargo doc --workspace --no-deps --open` |
| 文档测试 | `cargo test --workspace --doc` |
| 构建（PostgreSQL + rustls） | `cargo build -p ring-orm --features postgresql,rustls` |
| 构建（PostgreSQL + native-tls） | `cargo build -p ring-orm --features postgresql,native-tls` |
| 构建（MySQL + rustls） | `cargo build -p ring-orm --features mysql,rustls` |
| 构建（SQLite） | `cargo build -p ring-orm --features sqlite` |
| 构建（SQLite + rustls） | `cargo build -p ring-orm --features sqlite,rustls` |
| 构建（带日志） | `cargo build -p ring-orm --features tracing` |
| 测试（带日志） | `cargo test --workspace --features tracing` |
| 构建（默认：无驱动、无 TLS） | `cargo build -p ring-orm` |
| TLS 互斥负向校验（**必须失败**） | `cargo build -p ring-orm-db --features 'native-tls,rustls'` |
| 安全红线自查 | `git grep -n --untracked "unsafe" -- '*.rs'` |
| 依赖审计（若引入 `cargo-deny`） | `cargo deny check` |

> ⚠️ 不要用 `--all-features`：它会同时打开 `native-tls` 与 `rustls`，被编译期互斥保护拦下（见 5.6）。

**定义"完成"的最小集合**：`fmt --check` + `clippy -D warnings` + `test --workspace` + 新增公开项都有文档。

---

## 11. 提交与协作

### 11.1 提交信息

Conventional Commits，**英文 type/scope + 中文正文**：

```
feat(postgresql): 实现启动包与身份认证帧解析

- 新增 StartupMessage 编解码
- 补 3 个协议单测（含长度越界）
```

常用 type：`feat` `fix` `refactor` `docs` `test` `perf` `chore` `build`。
一次提交一件事；不把格式化与逻辑改动混在一起。

### 11.2 变更前自查清单

- [ ] 是否触碰红线（`unsafe` / `panic` / 阻塞 / 拼 SQL / 引入 `Send` 假设）？
- [ ] 依赖方向是否仍然单向（第 3.2 节）？
- [ ] 公开 API 的文档、示例、`# Errors` 是否齐备？
- [ ] 新增行为是否有对应测试（含失败路径）？
- [ ] 是否更新了本文件的「现状 / 特性 / 命令」相关小节？
- [ ] `clippy -D warnings` 是否干净？

### 11.3 遇到不确定时

- **优先问，不要猜。** 把选项、取舍、推荐各写成一句话再问。
- 不要为了「先让它编译通过」而暂时绕过红线；红线的临时例外最终都会变成永久例外。
- 不确定某个 compio API 的语义 → 查 docs.rs 对应版本，**不要凭 tokio 经验类推**。

---

## 12. 反模式对照表

| ❌ 不要 | ✅ 改为 |
| --- | --- |
| `unsafe { ... }` | 安全抽象 / 换 API / 上游 issue |
| `conn.fetch_all(&format!("... {id}"))` | `bind(id)` 参数化 |
| `Arc<Mutex<Pool>>` | `Rc<RefCell<Pool>>` + thread-per-core |
| `std::thread::sleep` | `compio::time::sleep` |
| `conn.query::<HashMap<_, _>>()` | serde `Deserialize` 映射到结构体 |
| 库路径里的 `.unwrap()` | 返回 `Err(Error::...)` 并附上下文 |
| 池连接跨线程移动 | 每线程一池 |
| `ring-orm-db` 里 `use ring_orm_postgresql::...` | 核心层定义 trait，驱动侧实现 |
| 门面把 `default` 设成启用驱动 | `default = []`，驱动由调用方显式开启 |
| 用 `#[ignore]` 跳过集成测试 | env 门控 + 打印跳过原因 |
| 一个 800 行的 `lib.rs` | 按职责拆模块 |
| 心跳 `loop { sleep; ping }` 忙等 | `interval` + 取消路径 |
| 演练性"大重构" | 提案 + 迁移路径 + 小步提交 |

---

## 13. 术语

| 术语 | 含义 |
| --- | --- |
| thread-per-core | 每个 OS 线程跑独立 `Runtime` 与独立事件循环，任务不跨线程迁移 |
| 完成式 IO | 操作提交时即交出 buffer 所有权，完成时连结果一起返回（`BufResult`） |
| `local thread` 亲和 | 连接/池只在创建它的线程上使用，API 不要求也不允许 `Send` 漂移 |
| `Dialect` | 数据库方言抽象：占位符、引用、分页、类型名等 |
| 门面（facade） | 根 crate：聚合 feature、重导出、给调用方统一入口 |
| 心跳 | 对空闲连接的周期性 / 借用前健康探测，失败即剔除 |
| 借用守卫（guard） | 从池取得连接的所有权包装，负责归还与坏连接上报 |

---

**最后一句**：这个仓库的价值不在"又一个 ORM"，而在**一个不许 `unsafe`、线程模型清晰、文档与测试都齐备的 compio 原生 ORM**。任何让这三点变模糊的改动，都不该合入。
