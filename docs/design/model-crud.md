# 模型 CRUD、软删除、钩子与时间字段

状态：需求 ✅ 已确认；API 形态与细节 ❓。

## 1. 已确认的需求

`#[derive(Model)]` 除了查询构建器，还要生成：

- `insert`
- `update`
- `delete`
- `select for update`

并且：

- **软删除**：宏可以设置软删除标记；存在软删除标记时，调用 `delete` 改为把标记字段更新为删除状态，而不是物理删除。
- **钩子**：宏可以设置 insert / update / delete 调用前、调用后的自定义钩子方法。
- **自动时间字段**：过程宏可以方便地自动设置 `create_time` / `update_time` / `delete_time`。
- **冲突规则**：自动设置 `create_time` / `update_time` / `delete_time` 的过程宏与“设置钩子”的过程宏同时存在时，**编译报错**。
- **无条件 update / delete**：如果没有条件，希望能尽量在**编译期给出 warning 级别提示**。

## 2. 待确认：调用形态

insert / update / delete 的 API 形态尚未确定。候选：

```rust
// A. 模型实例方法
user.insert(&pool).await?;
user.update(&pool).await?;
user.delete(&pool).await?;

// B. 查询构建器 + 变更内容
User::model().when_id_eq(1).update(user).bind(&pool).await?;
User::model().when_id_eq(1).delete().bind(&pool).await?;

// C. 两者都提供
```

需要确定：

- ❓ insert / update / delete 的入口在模型实例上还是在构建器上，或两者皆有。
- ❓ `update` 的 SET 来源：整模型实例、字段级 `.set_<field>(...)`、或两者。
- ❓ `insert` / `update` 的返回值（受影响行数、返回行、插入后的自增主键等）。
- ❓ `delete` 是否需要 `fetch_*` 那样的“返回被删行”形式（`DELETING`/`RETURNING`）。

## 3. 待确认：无条件 update / delete 的警告

- 目标：没有条件时发出编译期 warning，而不是运行期才发现全表更新/删除。
- 可行性：Rust 稳定版没有“注册自定义 lint”的能力；可以用**类型状态 + `#[deprecated]`** 让“无条件版本”的 `update` / `delete` 方法在调用点产生 warning（`#[deprecated(note = "...")]` 会指向调用处）。
- ❓ 你希望保留为 warning（可被 `#[allow(deprecated)]` 关掉），还是直接做成编译错误？我建议至少 warning；是否允许“无条件”作为显式逃生口也要定。
- ❓ “有条件”的判断：是否只要出现过 `when_*` / `or_when_*` 就算？带 `and` / `or` 分组、子查询条件是否也算。

## 4. 待确认：软删除

- ❓ 属性名与写法：例如字段上的 `#[soft_delete]`，还是 struct 上的 `#[soft_delete = "deleted_at"]`。
- ❓ 标记字段的 Rust 类型（时间类型？`bool`？例如 `deleted_at: Option<DateTime>` 或 `is_deleted: bool`）。
- ❓ `delete` 时写入的值：当前时间、固定 `true`、还是由宏/字段类型决定。
- ❓ 软删除后，普通 `select` 是否自动追加“未删除”过滤？`fetch_all` / `fetch_one` 是否默认隐藏软删除行？
- ❓ 是否需要 `with_deleted()` / `only_deleted()` 之类的查询控制。
- ❓ 软删除字段与 `delete_time` 自动时间字段是否是同一个字段，还是两个独立概念。

## 5. 待确认：钩子

- ❓ 钩子的声明方式：方法属性（如 `#[before_insert]` / `#[after_delete]`）、统一的 `#[hook(...)]`、还是 trait 约定（`fn before_insert(&mut self)`）。
- ⚠️ 实现约束：`#[derive(Model)]` 只能看到结构体自身的属性和字段，看不到另一个 `impl` 块上的方法。因此钩子的“启用”标记最好放在**模型级**（结构体属性或 derive 参数）上；单独的 `#[ring_orm::hooks] impl` 宏也需要模型侧的标记，才能实现“与自动时间字段同时存在 → 编译报错”。
- 候选形态：
  - A. 结构体属性 `#[hooks]` + 固定 trait 方法名（`before_insert` / `after_insert` / …）；
  - B. 结构体属性里直接给出方法路径；
  - C. 独立的 `impl` 属性宏（需要额外的模型级标记来解决互斥检测）。
- ❓ 钩子的签名：`&mut self` / `&self`？是否允许 `async`？返回值是 `()` 还是 `Result`（失败如何影响操作）？
- ❓ 钩子与事务的关系：钩子是否在同一个事务/同一条连接上执行？失败是否回滚？
- ❓ 钩子的作用范围：模型级还是构建器级；after 钩子能否拿到受影响行/返回数据。
- ❓ “自动时间 + 钩子同时存在 → 编译错误”的作用范围：同一模型内禁止？还是可以按字段/按操作区分？

## 6. 待确认：自动时间字段

- ❓ 属性名与绑定方式：字段上 `#[create_time]` / `#[update_time]` / `#[delete_time]`，还是 struct 级配置。
- ❓ Rust 类型：`chrono::DateTime<Utc>`、`time::OffsetDateTime`、自定义 newtype、还是数据库时间类型对应的类型；时区与精度。
- ❓ 值由客户端生成还是数据库生成（DB `DEFAULT now()` / 触发器）；若客户端生成，需要哪些时间源。
- ❓ `create_time` 仅在 insert 设置、`update_time` 仅在 update 设置、`delete_time` 仅在 delete 设置？还是每次操作都设置？
- ❓ 与软删除的关系（见 §4）。
- ❓ 与钩子宏互斥的确切判定（宏同时出现就编译错误，还是 Hook 实际存在才报错）。

## 7. 待确认：select for update

- ❓ API 形态：`fetch_all_for_update()`、`.for_update().fetch_all()`、还是独立方法。
- ⚠️ `SELECT ... FOR UPDATE` 只有在事务中才有意义（否则锁在语句结束后释放）；这要求 core 先提供事务 API，并且 `for update` 的执行必须在事务连接上。
- ✅ 核心层事务已确定为闭包式 `Connection::begin_transaction`（池入口为
  `PoolConnection::transaction`，待实现；不单独暴露 begin / commit / rollback，见
  [core-pool.md](core-pool.md)）；`for update` 查询应在事务闭包内基于闭包参数
  `&mut Transaction<'a>` 执行。
- ❓ 是否需要 `NOWAIT` / `SKIP LOCKED`。
- ❓ 与分页、聚合、软删除的组合规则。
