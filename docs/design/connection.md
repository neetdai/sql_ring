# 连接层：驱动无关的异步执行契约

状态：总体分层与 SQLite 兼容方向 🟡（2026-12-27 讨论，默认执行）；已由其他设计文档确认的条目在文中标 ✅；
具体 trait 签名、行结果缓冲所有权与取消语义 ❓。

## 1. 目标与边界

连接层是「协议层」与「连接池 / ORM」之间的一层，负责：

- 建立连接、维护连接生命周期与健康状态；
- 为 PostgreSQL / MySQL 驱动接入 compio 的 TCP / TLS 连接与认证流程；
- 为 SQLite 驱动隔离同步、阻塞的嵌入式引擎；
- 执行已渲染的 SQL 与绑定参数，返回结构化行结果和受影响行数；
- 向连接池暴露 `ping`、`reset`、可用性判断等驱动无关能力；
- 提供闭包式事务入口 `begin_transaction`；事务句柄的 `begin` / `commit` / `rollback`
  生命周期由驱动与核心层内部管理。

连接层不负责：

- 线协议的编解码（PostgreSQL 与 MySQL 的 `proto` 已各自实现；SQLite 的引擎适配属于驱动侧）；
- SQL 生成、占位符渲染与 ORM 的 `Model` / `QueryBuilder`（由方言与 ORM 层负责）；
- 连接池的排队、常驻/临时连接、心跳定时任务和 RAII guard（由 [core-pool.md](core-pool.md) 的核心层负责）；
- 具体数据库的类型语义与方言能力查询。

**SQLite 从现在开始作为连接层的兼容性硬约束。** 目标不是让 SQLite 模拟网络驱动，而是让同一套核心契约
同时容纳「异步网络连接」和「同步嵌入式引擎」两种执行后端。

## 2. 分层与依赖

```text
                   ring-orm（Model / QueryBuilder / #[Query]）
                                        │
                                        ▼
  ┌──────────────────────────────────────────────────────────────────────────┐
  │ ring-orm-db                                                              │
  │ Driver · Connection · Executor · Transaction · Pool<D>                   │
  │ Dialect / Capabilities · RowSet · Error                                  │
  └──────────────────────────────────────────────────────────────────────────┘
             ▲                         ▲                         ▲
             │                         │                         │
  ┌──────────┴───────────┐  ┌──────────┴───────────┐  ┌──────────┴───────────┐
  │ ring-orm-postgresql  │  │ ring-orm-mysql       │  │ ring-orm-sqlite      │
  │ proto + compio       │  │ proto + compio       │  │ proto + Rust engine  │
  │ transport/TLS/auth   │  │ transport/TLS/auth   │  │ in-driver sync       │
  └──────────────────────┘  └──────────────────────┘  └──────────────────────┘
```

- `ring-orm-db` **不认识任何具体数据库**（✅，见 [core-pool.md](core-pool.md)）。核心中不出现
  `Postgres` / `MySql` / `Sqlite`，也不暴露 socket、TLS、认证或线协议类型。
- 网络驱动的传输、TLS、认证和连接状态机留在驱动 crate；可共享的 compio 网络辅助代码放在驱动侧的公共模块，
  **不能放进 `Connection` 的公共契约**。
- SQLite 不实现任何字节流/连接器接口；它只实现同一套 `Driver` / `Connection` / `Executor` / `Dialect`。
- 协议层已经满足 sans-io、零拷贝（✅，见 [protocol.md](protocol.md)）；连接层负责把协议层需要的缓冲区、
  IO 和生命周期接起来，不修改协议层的借用视图模型。

## 3. 核心契约

### 3.1 `Driver`（驱动 / 方言类型）🟡

`Driver` 是 `Pool<D>` 的类型参数（✅，见 [core-pool.md](core-pool.md)）。它至少关联：

| 关联项 | 作用 |
| --- | --- |
| `Connection` | 该驱动创建出的连接类型 |
| `Dialect` | 占位符、标识符引用、分页、类型名、能力 |
| 连接配置 / 打开选项 | 驱动自己的配置类型；PostgreSQL/MySQL 放地址、用户、TLS 配置，SQLite 放文件路径与 PRAGMA |
| 建立连接 | 异步的“打开一条可用连接”；驱动负责自己的握手、认证或文件打开 |

约束：

- 配置类型由驱动定义，核心不尝试统一 PostgreSQL 的 host/user、MySQL 的 handshake 配置和 SQLite 的路径/PRAGMA。
- 连接建立属于驱动职责；池只负责何时调用它、在哪个线程上持有返回的连接。
- 连接的 `ping`、`reset` 与能力查询也是驱动实现的一部分；核心不能硬编码某个数据库的语义。

### 3.2 `Connection` 🟡

`Connection` 只暴露**生命周期**，不暴露查询方法：

| 能力 | 语义 |
| --- | --- |
| `ping` | 驱动最轻量的健康检查；PostgreSQL 可以是 `SELECT 1`，MySQL 是 `COM_PING`，SQLite 可以是本地轻量语句或无网络往返的检查 |
| `reset` | 归还连接前清理会话状态；具体清理内容由驱动定义（事务回滚、语句缓存、PRAGMA 等） |
| `is_usable` | 同步判断传输/协议/文件句柄是否已损坏；损坏的连接绝不再回流 |
| `get_mut_executor` | 返回借用连接的执行器 `&mut Self`；`&mut Self` 实现 `Executor<'a>` |
| `begin_transaction` | 闭包式事务入口：开启事务、执行闭包、按返回的 `Result` 提交或回滚；不向用户暴露裸的 `begin` / `commit` / `rollback` |
| `close` | 优雅关闭连接；是否需要异步协议告别由驱动决定 |

约束：

- **不要求 `Send`**（✅ 来自现有核心/线程模型约束）：网络驱动连接保持 `!Send`；SQLite 的线程适配在驱动内部完成。
- 不要求提供 `Io` / `Connector` / TLS / 认证方法；这些是网络驱动内部实现的一部分。
- 不在 `Connection` 上暴露 `COPY`、通知、服务端取消、多结果集等数据库特有能力；需要时通过驱动扩展 trait 或驱动具体类型提供。
- 查询执行走 `Executor`；这样同一个连接对象既能被池管理，又不会把不同数据库的执行模型塞进生命周期 trait。
- 异步 `Connection` 的 `Drop` 与 `close` 如何配合（尤其是 PostgreSQL `Terminate` / MySQL `COM_QUIT` 这种需要写协议数据的优雅关闭）仍待确认，见 §10。

### 3.3 `Executor` 🟡

`Executor<'a>` 是“能执行查询并取回结果”的抽象，实现给借用连接 / 事务的引用：

- `&'a mut Connection`（各驱动的连接类型；通过 `Connection::get_mut_executor()` 取得）；
- `&'a mut Connection::Transaction<'a>`（事务句柄的引用）；
- 后续的 `PoolConnection<D>` / `Pool<D>`（按同一语义实现，待实现）。

`Executor<'a>` 的 `'a` 是连接 / 事务借用的生命周期；`fetch_all` / `fetch_one` /
`fetch_stream` 消费 `self`（即该引用），因此结果流可以把连接借用带进游标。`Executor` 本身
不再把 `FetchStream<'a>` 作为驱动关联类型：结果流由核心具体类型 `FetchStream<Cursor, R>`
表示，驱动只实现 `RowCursor` 与 `fetch_cursor`。

职责：

- 接收经过 `Dialect` 渲染的 SQL 与绑定参数，按调用方选择的 `Row` / 输出容器返回全部行、
  首行或结果流；
- 负责把驱动内部的语句准备/缓存（PostgreSQL 的 Parse/Bind、MySQL 的 prepared statement、SQLite 的预编译语句）
  隐藏在驱动实现中，不要求每次执行都发生网络往返；
- 让查询构建器与 `#[Query]` 不依赖具体是池、连接还是事务，只依赖 `Executor`。

**不要在核心假设**：必须服务端 prepare、必须有通知、必须支持多结果集、必须支持一次发送多条语句、必须能网络取消。
这些都不是 SQLite 具备的能力，也不是 PostgreSQL/MySQL 共同具备的能力。

### 3.4 `Transaction` 🟡

- 事务生命周期由闭包式 `Connection::begin_transaction` 控制（✅，2027-01-01 调整；
  `PoolConnection::transaction` 后续以相同语义转发，见 [core-pool.md](core-pool.md)）；
  不向用户暴露 `begin` / `commit` / `rollback`。
- 事务句柄是 `Connection::Transaction<'a>`，持有开启它的连接借用；`&mut Transaction` 实现
  `Executor`，供闭包内查询使用。用户只拿到 `&mut`，不能手动提交或回滚。
- `Transaction::get_mut_executor()` 返回 `&mut Transaction`，用于在同一事务闭包内连续执行
  多条查询。
- `Transaction::begin` / `commit` / `rollback` 的底层 SQL 与错误处理由驱动负责：
  PostgreSQL/MySQL 使用各自的事务语句；SQLite 需要映射到 `BEGIN DEFERRED / IMMEDIATE / EXCLUSIVE` 等模式。
- 若将来支持隔离级别、只读事务或 savepoint，应通过驱动能力/方言映射，不能把 PostgreSQL 的
  isolation level 语法当成所有驱动的前提。SQLite 的事务模式与隔离级别语义不同，具体 API 待确认。

### 3.5 `Pool<D>` 与连接层的关系

连接池的三个数量配置（`min_idle_size` / `max_idle_size` / `max_usable_size`）、
常驻/临时连接、`push_head` 归还、心跳定时器和 RAII guard 均沿用 [core-pool.md](core-pool.md)（✅）。

连接层只提供池需要的能力：

- 建立连接；
- `ping`（心跳和借用前探测）；
- `reset`（会话清理）；
- `is_usable` / 错误分类；
- 执行 `Executor` 语句。

池不关心连接背后是 compio socket、TLS 流还是 SQLite 工作线程句柄。连接的可变状态（事务中、会话脏状态等）
由池的连接状态机与驱动共同维护；驱动报告错误，池决定丢弃或归还。

## 4. 行结果与缓冲所有权

这是 SQLite 兼容性最关键的抽象，也是当前协议层与连接层之间需要明确的地方。

### 4.1 问题

PostgreSQL/MySQL 的协议层已经提供零拷贝的借用视图：`DataRow` / `BinaryRow` 的字符串和字节值借用输入缓冲。
但：

- 网络驱动的接收缓冲属于连接/codec，**不能把行生命周期直接绑在连接的临时读缓冲上**；
- SQLite 的同步引擎在驱动内部的工作线程上运行，引擎内部指针不能跨线程借给 compio 线程；
- ORM 的 serde 行解码需要在一个稳定缓冲上借用字段（核心在 `row.rs` 把 `RowView` 适配为
  serde map；✅，见 [query-attribute.md](query-attribute.md)）。

### 4.2 建议模型 🟡

驱动通过 `RowCursor::Row<'a>` 暴露原始行视图；trait 层当前已落地 `RowView` / `ValueRef` 与
serde 行反序列化适配（业务类型直接 `#[derive(serde::Deserialize)]`）：

```text
执行查询
   │
   ▼
RowCursor::Row<'a>: RowView（借用或拥有稳定行缓冲）
   │  get() -> ValueRef<'_>
   ▼
serde::Deserialize<'de>
   ▼
T 或 Vec<T>（由调用方/ORM 决定所有权）
```

- 行视图的借用生命周期用 GAT（`RowCursor::Row<'a>`）表达；核心适配器把列名 / 列值作为 serde
  map 交给 `Deserialize<'de>`，其 `'de` 绑定行缓冲的借用生命周期。
- 连接层可以让 `RowSet` 拥有连续 / 分块缓冲，并让 `RowRef<'row>` 实现 `RowView`；`RowSet`
  不依赖连接对象，也不依赖下一次网络读取（具体类型待实现）。
- `fetch_all` / `fetch_one` 当前把每行解码成拥有所有权的 `T`（serde `DeserializeOwned`）；
  借用型模型的生命周期必须与一个拥有缓冲的对象绑定，具体形态待确认。
- `fetch_stream` 返回的核心 `FetchStream` 逐行解码为拥有的 `T`；原始 `Row` 视图只在 `next`
  调用期间存活。
- PostgreSQL/MySQL 可以把协议层解析出的行数据放入驱动拥有的缓冲；SQLite 工作线程把结果写入
  驱动拥有的缓冲，再交回调用方线程；引擎到该缓冲有一次边界搬运，之后由 serde 适配器仍在
  行缓冲上解码。

如果未来支持批次流式结果，应以“拥有缓冲的批次（batch）”为单位返回，批次由调用方消费并释放；
不能直接把连接内部临时缓冲借给用户跨越 `await` 持有。

## 5. 方言、能力与错误

### 5.1 `Dialect` 与能力查询 🟡

方言负责表格中会变化的差异，核心只依赖抽象能力：

| 差异 | 归属 |
| --- | --- |
| 占位符（`$1` / `?` / `:name`） | `Dialect` |
| 标识符引用（`"x"` / `` `x` `` / `"x"`） | `Dialect` |
| 分页语法 | `Dialect` |
| SQL 类型名称与模型类型映射 | `Dialect` / 类型层 |
| `RETURNING`、`FOR UPDATE`、多结果集、通知、COPY 等 | 能力查询 + 驱动扩展 |
| 错误码与错误分类 | 驱动 + 核心错误分类 |
| 事务模式/隔离级别语法 | 驱动/方言 |

能力查询应当是**绑定到驱动/连接的可查询属性**，而不是核心里的静态布尔常量：数据库版本会改变能力
（例如 SQLite 3.35+ 的 `RETURNING`、MySQL 与 MariaDB 的差异、PostgreSQL 版本差异）。查询构建器/CRUD
在生成依赖某能力的 SQL 前应能询问；不支持时返回明确错误，而不是生成数据库不认识的语法。

### 5.2 错误模型 🟡

核心保持单一 `Error` 枚举（✅，见 [README.md](README.md) 的全局约定）。
连接层需要保证：

- 协议错误/传输错误/数据库错误可以区分；数据库错误的原始 code 保留；
- 不把 PostgreSQL 的 SQLSTATE 当成所有数据库的共同事实：MySQL 返回数字错误号，SQLite 返回结果码/扩展结果码；
- 为了跨库的“唯一约束冲突”“锁等待/死锁/可重试”“连接断开”等判断，驱动提供归一化分类（建议在核心定义
  与方言无关的错误分类，具体枚举形态待确认）；
- 错误分类必须保留原始信息，不把所有错误压成字符串。

### 5.3 超时与取消 🟡

- 连接池获取超时由核心池负责（遵循现有连接池设计）；操作超时、建连超时与心跳超时需要在连接层/驱动层
  有明确路径（现有协作约定要求所有可能长期挂起的 await 都有超时或取消路径，见 [Agent.md](../../Agent.md) 5.3）。
- 不把“取消”建立在网络协议上：PostgreSQL 的 `CancelRequest`、MySQL 的终止/KILL 不是 SQLite 的能力。
- 若调用方停止等待，驱动必须决定：
  - 操作能否真正取消；
  - 若不能取消，连接是等待完成后回收，还是直接标记不可用并关闭；
  - 绝不能把仍有未完成操作的连接归还到池中。
- SQLite 同步操作通常无法安全中断；其默认策略应与驱动能力一致，并在文档中说明超时后的连接处置。

## 6. SQLite 的执行模型

### 6.1 同步引擎与线程边界

SQLite 路线确认为纯 Rust、不依赖 SQLite C 库（✅，见 [README.md](README.md)）。
无论具体引擎选型如何，其典型接口是同步的文件 I/O 与 CPU 计算，**不能直接在 compio 的 thread-per-core
线程上执行阻塞调用**。

因此 SQLite 驱动内部需要一种执行适配，二选一（🟡，对核心接口透明）：

- **每连接一个驱动内部工作线程**：连接句柄在调用方线程，命令通过通道发送；工作线程独占 SQLite 引擎状态；
- **compio blocking 执行器**：把同步调用交给 blocking 执行器；需要谨慎处理连接状态在调用间的所有权与线程约束。

推荐先按“每连接一个工作线程”建模，因为它天然承载事务状态、预编译语句和未完成操作；后续可以按照基准测试结果替换。
工作线程属于驱动实现，不改变 `Pool<D>` 的线程本地语义，也不要求核心/调用方加 `Send`。

### 6.2 生命周期与 `Drop`

- SQLite 连接的 RAII guard `Drop` 必须同步、不阻塞（✅，见 [core-pool.md](core-pool.md)）；
- 不能在 `Drop` 中 `join` 工作线程，也不能等待 SQLite 完成长操作；
- 关闭连接时通过通道通知工作线程，工作线程在通道关闭后自行退出并释放引擎/文件句柄；
- 归还池与丢弃连接的决定仍由核心的 `PoolConnection` 状态机做出。

### 6.3 SQLite 的差异清单

- **无网络、无认证、无 TLS**：`ping` 是本地轻量操作；连接池的心跳策略可对 SQLite 配置较低频率或关闭。
- **动态类型**：SQLite 只有存储类与类型亲和性，表达式列的声明类型可能缺失；行解码应由目标 Rust 类型和实际值驱动，
  不能要求 PostgreSQL OID 式的完整列类型信息。
- **事务模式**：`DEFERRED` / `IMMEDIATE` / `EXCLUSIVE`，支持 savepoint；没有 PostgreSQL 那种标准隔离级别配置。
- **锁定与并发**：单写者、文件锁、`SQLITE_BUSY`；连接层需允许驱动配置 `busy_timeout`、WAL 等 PRAGMA。
- **会话状态**：每条连接的 PRAGMA、临时表等属于会话；`reset` 需由驱动定义清理范围。PRAGMA 应在每次建连时初始化。
- **内存数据库**：`:memory:` 默认每个连接是独立数据库；池的 `max_usable_size > 1` 时必须使用共享缓存 URI
  或限制为单连接，驱动应在文档/配置中明确。
- **SQL 能力**：支持 `RETURNING`（3.35+），不支持 `FOR UPDATE`、COPY、LISTEN/NOTIFY；能力查询与错误需明确表达。
- **纯 Rust 引擎**：实现选择与成熟度是风险项，但不是连接层抽象本身的阻塞项；连接层先用同步 mock 驱动验证边界。

## 7. 三类驱动的连接层职责

| 部分 | PostgreSQL | MySQL / MariaDB | SQLite |
| --- | --- | --- | --- |
| 协议层 | 已完成 `proto`（✅） | 已完成 `proto`（✅） | 无网络协议；已完成文件格式解析层 `proto`（✅），引擎/VFS 待实现 |
| 传输 | compio TCP / TLS | compio TCP / TLS | 本地文件 / 内存 |
| 认证 | MD5 / SCRAM 等（连接层实现） | `mysql_native_password` / `caching_sha2_password` 等（连接层实现） | 无 |
| 执行适配 | compio 完成式 IO + 协议状态机 | 同左 | 驱动内工作线程/blocking 适配 |
| 语句 | 服务端 Parse/Bind/Execute，语句复用由驱动控制 | 服务端 prepared statement，语句复用由驱动控制 | 本地预编译语句 |
| 错误 | SQLSTATE | 数字错误码 | 结果码/扩展结果码 |
| 关闭 | `Terminate` 需要异步写；Drop 兜底 | `COM_QUIT` 需要异步写；Drop 兜底 | 同步关闭引擎/文件 |

连接层实现时，PostgreSQL/MySQL 的 `proto` 模块继续只负责字节与消息；驱动自己的 `conn` / `codec` 模块负责
`Io`、缓冲生命周期、认证、超时和状态机。SQLite 不引入这两类模块。

## 8. 兼容性红线（实现时逐条检查）

- [ ] `Connection` 不要求字节流/连接器/TLS/认证接口；SQLite 不需要实现它们。
- [ ] 核心不给 `Connection` / `Executor` / `Pool` 增加 `Send` 约束。
- [ ] 行结果不把生命周期绑在连接的临时读缓冲上；使用拥有的 `RowSet` / 批次。
- [ ] 核心不把 SQLSTATE、PostgreSQL OID 或某个数据库的列元数据当成共同前提。
- [ ] 核心不强制服务端 prepare、通知、COPY、多结果集、网络取消等能力。
- [ ] 不在 compio 运行时线程上阻塞执行 SQLite 同步操作。
- [ ] `Drop` 不等待异步关闭或工作线程 `join`。
- [ ] `Pool<D>` 的常驻/临时连接、心跳、RAII guard 与闭包事务语义不因新增驱动而改变。
- [ ] 连接配置、TLS、认证留在驱动侧；核心只依赖驱动关联类型。

## 9. 实施顺序与验证

建议按以下顺序实现，避免先写死网络驱动后再回改核心：

1. **核心契约 + 同步 mock 驱动**
   定义 `Driver` / `Connection` / `Executor` / `Transaction` / `RowSet` / 能力查询 / 错误分类；
   先用一个同步、带工作线程、返回拥有行缓冲、`!Send` 句柄的 mock 驱动跑通连接池、心跳、归还、事务闭包测试。
   这一步相当于提前验证 SQLite 的形状。
2. **PostgreSQL 连接层**
   复用 `proto`，实现 compio 传输/TLS、认证、状态机、语句执行、错误映射和连接关闭。
3. **MySQL 连接层**
   复用 `proto`，实现握手/认证、命令执行、prepared statement 生命周期、错误映射和连接关闭。
4. **SQLite 驱动**
   纯 Rust 引擎 + 驱动内同步执行适配 + SQLite 方言/类型/能力；用临时文件和内存数据库做确定性测试。

测试分层：

- **单元**：协议编解码（已有）；能力/方言映射；错误分类；行缓冲与借用解码；mock 驱动状态机。
- **连接层**：用内存双工或脚本化服务器验证握手、认证、超时/取消、坏连接丢弃；真实数据库测试用环境变量门控
  （PostgreSQL/MySQL），SQLite 用临时文件或内存数据库。
- **SQLite 兼容验证**：至少有一个 `!Send`、同步工作线程、返回自有行缓冲的驱动通过同一套池/事务/查询测试；
  若必须修改核心才能通过，说明抽象还有网络假设。

## 10. 待确认问题

1. ❓ `Driver` / `Connection` / `Executor` 的最终 trait 签名、关联类型和 `ConnectOptions` 形态。
2. ❓ 行缓冲类型（`Vec<u8>` / `Bytes` / 分块缓冲）与流式批次 API；`fetch_all` 返回带借用生命周期类型的规则。
3. ❓ 操作超时/取消的 API 与连接处置策略；SQLite 是否提供引擎级中断能力。
4. ❓ SQLite 是每连接一个工作线程，还是共享 blocking 执行器；连接池数量与线程数量的关系。
5. ❓ 能力查询 API 的形态（trait 方法/能力结构/运行期版本判断）及 `RETURNING`、`FOR UPDATE` 等能力的表达方式。
6. ❓ 错误分类枚举及“可重试/唯一冲突/锁等待”在各驱动间的归一化规则。
7. ❓ 事务选项（隔离级别、只读、savepoint、SQLite 事务模式）的公共 API 与方言映射。
8. ❓ 异步 `close` 与 `Drop` 的分工；PostgreSQL `Terminate` / MySQL `COM_QUIT` 的优雅关闭时机。
9. ❓ 各驱动的 `reset` 语义边界（事务、语句缓存、会话变量/PRAGMA、临时表）。
10. ❓ 核心时间源是否继续注入（用于心跳/超时的确定性测试），还是直接使用 compio 时间。
11. ❓ 连接池是否需要在驱动配置层预留主从/多地址选择；连接层只暴露单一连接建立能力，还是也承载路由策略。
12. ❓ SQLite 纯 Rust 引擎的最终选型与它提供的同步/中断/类型元数据接口。

## 11. 与现有设计文档的关系

- 连接池、常驻/临时连接、心跳、RAII guard、闭包事务：[core-pool.md](core-pool.md)（✅）
- 协议层手写、sans-io、零拷贝：[protocol.md](protocol.md)（✅）
- 行解码（serde `Deserialize`）：[query-attribute.md](query-attribute.md)（✅）
- 数据库命名、方言隔离、纯 Rust SQLite 路线：[README.md](README.md)（✅）
- 线程模型与红线：[Agent.md](../../Agent.md)
