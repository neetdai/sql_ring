# `#[derive(ring_orm::Model)]`

状态：属性与生成的接口面 ✅ 已确认；标 🟡 / ❓ 的见各节。

## 1. 目标

`Model` 派生把结构体变成可查询的模型：编译期拿到表名、列名、主键、列类型，生成类型安全的 `when_*` 查询方法，而不是让调用方拼 SQL 字符串。

## 2. 使用形式

```rust
#[derive(Debug, ring_orm::Model)]
#[table = "users"]                    // 可省略
struct User {
    #[primary_key]
    id: u8,
    #[column = "display_name"]        // 可省略
    name: String,
    bio: Option<String>,
    #[skip]
    cache: u64,
}
```

| 属性 | 位置 | 作用 | 缺省 |
| --- | --- | --- | --- |
| `#[table = "..."]` | struct | 表名（原样使用，渲染时由方言加引号） | 结构体名转 snake_case，**不自动复数** 🟡 |
| `#[column = "..."]` | 字段 | 列名 | 字段名 🟡 |
| `#[primary_key]` | 字段 | 标记主键，写入 `Model` 元数据 | 无 |
| `#[skip]` | 字段 | 不映射为列；不生成对应的 `when_*` / `select_*` | 无 |

- ✅ `Option<T>` 字段表示可空列。
- 🟡 v1 只支持具名字段的结构体；不支持元组结构体与泛型模型。

## 3. 生成的接口

对每个模型生成：

- `impl ring_orm::Model for User`：表名、列元数据、主键等关联常量；
- `impl serde::Deserialize<'de> for User`（由 serde derive 或模型宏生成）：从行视图解码（按列名
  匹配字段的 `#[column]` 名或字段名；`NULL` 与 `Option<T>` 语义；核心在 `row.rs` 把 `RowView`
  适配为 serde map；结构体需实现 `Default`，`#[skip]` 字段取其 `Default` 值；见
  [query-attribute.md](query-attribute.md)）；
- 模型专属的查询构建器 `UserQuery`，以及 `User::model() -> UserQuery`；
- 每个字段的 `select_<field>() -> ScalarQuery<T>`（用于子查询投影与单列查询）；
- `insert` / `update` / `delete` / `select for update`（需求已确认，API 形态见 [model-crud.md](model-crud.md)）；
- 软删除标记、钩子、自动时间字段相关的宏属性（需求已确认，形式见 [model-crud.md](model-crud.md)）。

**为什么要生成新的 `UserQuery` 类型**：`QueryBuilder<T>` 定义在 `ring-orm-db` 中，属于外部类型；Rust 的 inherent impl 不能为 `QueryBuilder<User>` 添加方法。因此派生宏为每个模型生成一个本地 newtype（如 `UserQuery`），把 `when_*` 方法放在它上面，内部转发给通用构建器。这是 coherence 规则决定的，不是风格选择。

生成代码示意：

```rust
pub struct UserQuery { /* 内部持有 QueryBuilder<User> */ }

impl User {
    pub fn model() -> UserQuery { /* ... */ }
}

impl UserQuery {
    pub fn when_name_eq<T: Into<String>>(self, value: T) -> Self { /* ... */ }
    pub fn select_id(self) -> ScalarQuery<u8> { /* ... */ }
    // ...
}
```

🟡 `User::model()` 是生成在 `impl User` 上的 inherent 关联函数，调用时不需要额外 `use` trait。

## 4. 列元数据（Model trait）

至少暴露：

| 元数据 | 用途 |
| --- | --- |
| 表名 | 所有 SQL 的 FROM |
| 列名表 | SELECT 投影、INSERT/UPDATE 的列清单 |
| 是否可空 | `Option<T>` 判断、DDL 生成 |
| 是否主键 | 主键标识、后续 CRUD / DDL |
| Rust 类型 → SQL 类型映射 | 参数绑定、结果解码、schema 同步 |

`#[skip]` 的字段不进入元数据。

## 5. 类型映射（草案，🟡）

- ✅ 模型元数据只保存 Rust 类型与列信息，**与方言无关**；同一个 `Model` 可以在多个数据库复用。
  Rust 类型 → 具体 SQL 类型（PostgreSQL 的 `int2`、MySQL 的整数类型、SQLite 的存储类等）的映射
  由 `bind(&pool)` 时的驱动 / 方言（`Pool<D>` 的 `D`）决定。
- ✅ 行解码统一使用 serde 的 `Deserialize`（取代早期文档中的 `FromRow` / 自定义行解码 trait，见
  [query-attribute.md](query-attribute.md)）；核心提供 `RowView` → serde map 的适配。

首批类型：

| Rust 类型 | PostgreSQL 类型 | 说明 |
| --- | --- | --- |
| `bool` | `boolean` | |
| `i16` | `int2` | |
| `i32` | `int4` | |
| `i64` | `int8` | |
| `u8` | `int2` | 读取时检查 `0..=255`，越界返回类型错误 |
| `f32` | `float4` | |
| `f64` | `float8` | |
| `String` / `&str` | `text` | |
| `Vec<u8>` | `bytea` | |
| `Option<T>` | 同 `T`，允许 `NULL` | |

完整类型表（`numeric`、时间、`uuid`、`json`、数组等）随驱动实现补齐；MySQL / SQLite 映射表在各自驱动里定义。

## 6. 待确认

- ❓ `#[primary_key]` 的消费方：insert / update / delete / select for update 已确认要生成（见 [model-crud.md](model-crud.md)），但主键如何参与这些操作尚未定义。
- ❓ 表名默认值（snake_case、不自动复数）、列名默认值是否接受；是否允许 schema 前缀（`#[table = "public.users"]`）。
- ❓ `select_<field>()` 是否也支持直接取单列集合（`Vec<u8>`），还是只用于子查询投影。
- ✅ 行映射按列名匹配；结构体必须实现 `Default`；`#[skip]` 字段在 `Deserialize` 构造时取其 `Default` 值。
- ❓ 缺少映射字段所需列时的行为（当前按返回错误记录）、类型不符 / 多余列的处理。
