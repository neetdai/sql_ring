# Schema 同步（三档模式）

状态：三档模式、严格三选一、默认档、模式 1 的环境变量与 `.env` 行为、模式 2 的初始化入口 ✅ 已确认；
其余标 🟡 / ❓。

## 1. 三个 feature（✅）

| feature | 模式 | 编译期 | 运行时 |
| --- | --- | --- | --- |
| `schema-build` | 1 | 连数据库，检查并创建/修改表 | 不再检查 |
| `schema-runtime` | 2 | 不连库 | `ring_orm::init(&pool).await` 时连库，检查并创建/修改**一次**，之后不再检查 |
| `schema-none` | 3 | 不检查 | 不检查 |

- ✅ 必须**恰好**选择一个（严格三选一）：一个都没选 → 编译错误；同时选两个及以上 → 编译错误。
- ✅ 三档 feature 挂在 `ring-orm`（门面）上。
- ✅ 默认档：`schema-runtime`（不连库，运行时检查一次）；门面 Cargo 的 `default` 为
  `["schema-runtime"]`（驱动与 TLS 仍不默认）。
- ✅ 因为严格互斥，选择 `schema-build` 或 `schema-none` 时必须关闭默认 feature：

  ```toml
  # schema-build
  ring-orm = { version = "...", default-features = false, features = ["postgresql", "schema-build"] }
  # schema-none
  ring-orm = { version = "...", default-features = false, features = ["postgresql", "schema-none"] }
  ```

- 🟡 已知代价：Cargo 的 feature 统一可能让同一依赖图里多个依赖方的不同选择合并，从而触发
  “同时选了两个”的编译错误。严格三选一是维护者明确确认的要求，接受该约束并
  在文档中写清 `default-features = false` 的用法。

## 2. 模式 1（`schema-build`）

- ✅ 参考 sqlx：编译期连接数据库，由过程宏在编译时完成检查与建/改表。
- ✅ 连接配置来自环境变量，并且编译期读取 `.env`（`dotenvy`）。
- ✅ 只认**一个**环境变量：`RING_ORM_DATABASE_URL`（项目专用，不做多变量回退，不读取 `DATABASE_URL`）。
- ✅ 找不到变量 → **编译失败**，错误信息提示需要设置 `RING_ORM_DATABASE_URL`。
- 🟡 已知代价：过程宏 crate 需要依赖数据库驱动（或至少一个阻塞客户端），构建期依赖数据库可达性与网络。按接受处理。
- ❓ 多个模型时是每个派生宏各自连库，还是集中一次连接统一检查 / 建改表（避免并发 DDL 与顺序问题），
  在实现前细化。
- ❓ 是否需要在编译期也校验 `#[Query]` 的 SQL（见 [query-attribute.md](query-attribute.md)）。

## 3. 模式 2（`schema-runtime`，默认）

- ✅ 编译期不连库。
- ✅ 初始化入口是显式的 `ring_orm::init(&pool).await`：传入将要使用的 `Pool<D>`，由它连接数据库
  并检查/建改表。
- ✅ 检查并创建/修改表**只做一次**，之后不再检查。
- ✅ “一次”的作用域是**进程级**：多线程、多次初始化（每线程各自的 `Pool<D>`）也只扫描一次，
  避免重复浪费资源。
- ✅ 全部 `Model` 通过**自动注册**收集（A 方案）：`#[derive(Model)]` 时自动登记，运行时遍历。
- ❓ 自动注册的具体实现（`inventory` 一类的分布式静态注册）以及未使用模型可能被链接器裁剪的问题。
- ❓ 进程级只做一次在 thread-per-core 多线程环境下的同步方式（首个调用者执行、其余线程如何等待/跳过）。
- ❓ 进程级检查失败后的行为：是否缓存失败结果、是否允许重试/重新检查。

## 4. 模式 3（`schema-none`）

- ✅ 编译与运行时都不检查表结构；用户自行保证数据库与模型一致。

## 5. 检查与 DDL 策略（🟡 默认）

- 缺表 → `CREATE TABLE`；
- 缺列 → `ALTER TABLE ... ADD COLUMN`；
- 类型 / 约束不一致 → 报错（不自动改类型）；
- 不自动 drop 多余列、不做重命名、不迁移数据；
- **只增不删**。
- ❓ 约束（主键、`NOT NULL`、唯一）如何比较与报告，实现时细化。

## 6. 与迁移系统的关系（🟡）

- v1 不另建迁移文件系统；Model schema 同步就是建表/改表的唯一官方路径。
- 需要破坏性变更（类型变更、删除列）时由用户手工执行 DDL，并同步模型。

## 7. 错误

- 需要新增错误变体，例如 `SchemaMismatch { table, detail }`、`SchemaUnavailable` 等（名称实现时定）。
