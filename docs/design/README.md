# ring-orm 设计文档

本目录记录各模块的**设计决定**。项目正式名称为 `ring-orm`（核心 `ring-orm-db`、PostgreSQL 驱动
`ring-orm-postgresql`）。仓库目录名 `sql_ring` 与根 [AGENTS.md](../../AGENTS.md) 中描述的 `sql-ring`
五 crate 方案是**过时且未开始**的内容，不作为设计或实现依据；早期协作约定见 [Agent.md](../../Agent.md)，
与本文档及其子文档已确认标记冲突时，以设计文档为准。

## 状态标记

| 标记 | 含义 |
| --- | --- |
| ✅ | 已确认：维护者明确同意，可直接作为实现依据 |
| 🟡 | 默认执行：按讨论中的提案记录，尚未被否决；实现时先照此做，可随时推翻 |
| ❓ | 待确认：需要维护者给出方向 |

## 文档

| 文档 | 内容 |
| --- | --- |
| [core-pool.md](core-pool.md) | 核心层：`Driver` / `Connection` / `Transaction` 结构与 `Pool<D>` 线程本地池、归还、心跳、闭包事务 |
| [connection.md](connection.md) | 连接层：驱动无关的异步执行契约、行结果缓冲所有权、SQLite 同步执行适配 |
| [protocol.md](protocol.md) | 协议层：手写、sans-io、零拷贝，与 IO 层分离 |
| [model-derive.md](model-derive.md) | `#[derive(ring_orm::Model)]`：属性、生成的接口、列元数据与类型映射 |
| [query-builder.md](query-builder.md) | 模型查询构建器：`when_*` / `or_when_*` / `and` / `or`、子查询、排序分页、终端方法 |
| [query-attribute.md](query-attribute.md) | `#[ring_orm::Query]`：SQL 属性宏、占位符、返回值映射、泛型 `Deserialize<'row>` |
| [model-crud.md](model-crud.md) | insert / update / delete / select for update、软删除、钩子、自动时间字段 |
| [schema-sync.md](schema-sync.md) | schema 三档模式：编译期检查 / 运行时检查 / 不检查 |
| [postgresql-client.md](postgresql-client.md) | PostgreSQL 客户端范围、compio 约束、里程碑 |
| [tracing.md](tracing.md) | 可选 tracing feature 与埋点范围 |

## 全局约定

- ✅ **命名**：项目与包名统一为 `ring-orm` / `ring-orm-db` / `ring-orm-postgresql`（代码路径
  `ring_orm::*`）；`sql_ring` / 根 `AGENTS.md` 中的 `sql-ring` 方案已过时且未开始。
- ✅ **公开 API 不接受运行时 SQL 字符串**。SQL 只来自：`Model` 派生的查询构建器、
  `#[ring_orm::Query]` 的编译期 SQL 字面量，以及内部协议 / 迁移代码。
- ✅ 标识符（表名、列名）来自编译期元数据；值一律参数绑定。
- ✅ 生成代码与手写代码都不使用 `unsafe`。
- ✅ **协议层**：所有数据库协议（PostgreSQL / MySQL / SQLite 等）手写实现，不复用
  `postgres-protocol` / `postgres-types` 等第三方协议或类型库；协议层 **sans-io、零拷贝**，
  并与 IO 层分开实现（见 [protocol.md](protocol.md)）。
- ✅ **连接池与事务**：`Pool<D>` 的 `D` 是驱动 / 方言类型；`Model` 元数据与方言无关，同一个
  `Model` 可在多个数据库复用，方言在 `bind(&pool)` 时确定。`Pool<D>` 是线程本地池（`!Send`），
  按“最小常驻数量 / 最大常驻数量 / 最大可使用数量”管理常驻连接与临时连接；达到最大可使用数量
  时排队等待，超时返回池耗尽错误；启动创建或心跳补足最小常驻连接失败时返回错误并记录日志。
  事务只通过 `Pool::transaction` 闭包控制生命周期，不单独暴露 begin / commit / rollback；
  连接以 RAII guard `PoolConnection<D>` 暴露，`Drop` 同步归还到池中或关闭底层连接
  （见 [core-pool.md](core-pool.md)）。
- ✅ **行解码**：`#[derive(Model)]` 与 `#[Query]` 共用行解码 trait `Deserialize<'row>`
  （取代早期文档中的 `FromRow`），支持零拷贝借用行缓冲；`#[Query]` 函数支持泛型返回
  `T: Deserialize<'_>`。行映射按**列名**匹配字段（`#[column]` 名优先，否则字段名），目标结构体
  须实现 `Default`，`#[skip]` 字段取其 `Default` 值（见 [query-attribute.md](query-attribute.md)）。
- ✅ 方言差异只在驱动的 `Dialect` / 渲染层处理，构建器本身与数据库无关。
- ✅ SQLite 路线：**纯 Rust**（不引入 SQLite C 库）。
- ✅ schema 三档 feature 挂在 `ring-orm` 上，**严格三选一**；默认档 `schema-runtime`；
  模式 1 使用环境变量 `RING_ORM_DATABASE_URL`；模式 2 通过显式 `ring_orm::init(&pool).await`
  触发、进程级只做一次；运行时检查通过**自动注册**收集全部 `Model`（A 方案）。
- ✅ 条件支持 `when_*`（AND）、`or_when_*`（OR）、`and(组)` / `or(组)`（括号）和 `like_suffix`。
- ✅ `tracing` 做成可选 feature。

## 待确认问题汇总

1. ❓ `belong_to_model(parent_id)` 是否确实不产生 SQL 关联条件（当前按维护者给出的等价 SQL 记录为“不产生”）。
2. ❓ 标量子查询多列：编译期阻止（当前）还是运行期由数据库报错。
3. ❓ `and` / `or` 分组闭包签名；混用 `when_*` 与 `or_when_*` 时的优先级。
4. ❓ `when_*` 是否需要在参数为 `None` 时跳过条件（当前默认不跳过）。
5. ❓ 聚合函数范围与结果类型、数值族兼容规则。
6. ❓ CRUD / 软删除 / 钩子 / 自动时间字段 / select for update 的 API 形态（见 [model-crud.md](model-crud.md)）。
7. ❓ 运行时 schema 自动注册的具体实现（如 `inventory` 一类）与失败缓存策略；模式 1 是否顺带校验 `#[Query]` 的 SQL。
8. ❓ “主从情况”是否意味着需要读写分离路由；tracing 是否记录 SQL 参数值（见 [tracing.md](tracing.md)）。
9. ❓ `or_when_*_subquery` 是否存在；`like_*` 其他变体与通配符转义。
10. ❓ 行映射细节：缺少必需列时返回错误（当前默认）还是保留 `Default` 值；类型不符报错、额外列忽略
    （当前默认，见 [query-attribute.md](query-attribute.md)）。
11. ❓ `#[Query]` 执行器识别是否引入显式属性（如 `#[executor]`）；特殊返回类型（`()` / `ExecResult` /
    标量）与泛型 `T` 的判定规则和别名限制。
12. ❓ 连接池细节：等待超时字段名、配置默认值与校验、等待队列唤醒顺序、心跳配置项与补足失败重试时机；
    `PoolConnection::drop` 访问池的方式、`Drop` 中安全取出连接、临时连接跟踪与 guard 区分
    （见 [core-pool.md](core-pool.md)）。
13. ❓ 事务闭包细节：rollback 失败时的错误优先级、闭包 panic 时连接处理、是否支持嵌套事务 / savepoint
    （见 [core-pool.md](core-pool.md)）。
14. ❓ PostgreSQL 客户端细节：认证 / TLS / `sslmode` / 结果格式 / 语句缓存 / v1 类型覆盖 / 通知处理等
    （见 [postgresql-client.md](postgresql-client.md)）。
15. ❓ 连接层细节：`Driver` / `Connection` / `Executor` 的 trait 形态、`RowSet` 缓冲所有权、超时/取消语义、
    SQLite 同步执行适配与连接重置（见 [connection.md](connection.md)）。
