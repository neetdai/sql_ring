# `#[ring_orm::Query]` 属性宏

状态：占位符规范、返回值映射、函数体生成、泛型返回与 serde `Deserialize` 行解码 ✅ 已确认；
执行器识别与 SQL 校验范围 🟡 / ❓。

## 1. 形式

```rust
#[ring_orm::Query(
    "SELECT id, display_name FROM users WHERE display_name = :name AND id > :min_id"
)]
async fn list_by_name(
    pool: &ring_orm::Pool<Postgres>,   // 执行器
    name: String,                      // 绑定参数
    min_id: u8,
) -> Result<Vec<User>, ring_orm::Error> {
    // 函数体会被宏替换，可以留空。
}
```

- ✅ 属性参数必须是字符串字面量（编译期 SQL）。
- ✅ 只支持 `async fn`；宏保留函数签名，生成函数体。
- ✅ 不提供运行期 SQL 字符串入口；SQL 注入面被限制在编译期字面量内。
- 🟡 函数体必须是 `{}` 或不写实际逻辑，内容会被替换。

### 1.1 泛型返回与行解码（✅）

`#[Query]` 函数可以是泛型函数，返回类型 `T` 只要求实现 serde 的行解码 trait
`Deserialize<'_>`：

```rust
#[ring_orm::Query(
    "SELECT id, display_name FROM users WHERE display_name = :name AND id > :min_id"
)]
async fn list_by_name<T>(
    pool: &ring_orm::Pool<Postgres>,   // 执行器
    name: String,                      // 绑定参数
    min_id: u8,
) -> Result<T, ring_orm::Error>
where
    T: Deserialize<'_>,
{
    // 函数体会被宏替换，可以留空。
}
```

- ✅ 行解码使用 serde 的 `Deserialize`（取代早期文档中的 `FromRow` 与自定义行解码 trait）：
  `'de` 绑定行数据缓冲的生命周期；`fetch_*` 面向拥有所有权的目标类型（`DeserializeOwned`），
  借用型模型是后续的零拷贝扩展。
- ✅ 执行层输出**原始行视图**；核心在 `row.rs` 把 `RowView` 适配为 serde map，serde 负责把
  原始行转换为业务模型。行视图借用行缓冲的生命周期用 GAT 表达（见 [core-traits.md](core-traits.md)）。
- ✅ `#[Query]` 不要求返回具体模型：只要 `T: Deserialize<'_>` 即可，`T` 可以是模型、DTO、标量等。
- 🟡 泛型函数在签名中显式给出 `T: Deserialize<'_>` 约束（如示例）；宏生成的函数体依赖该约束才能编译。

## 2. 占位符（✅）

- 源码统一写命名占位符 `:name`。
- 编译期校验（不连数据库）：
  - 每个 `:name` 必须对应一个非执行器参数；
  - 每个非执行器参数至少被引用一次（🟡）；
  - 执行器参数名不能被占位符引用；
  - 重复的 `:name` 复用同一个参数值；
  - 词法分析需跳过字符串字面量、PostgreSQL dollar-quoted 字符串、注释，并且不把 `::` 类型转换当作占位符。
- 渲染由方言完成：

| 数据库 | 渲染 |
| --- | --- |
| PostgreSQL | `$1`, `$2`, …（按首次出现顺序编号） |
| MySQL / MariaDB | `?` |
| SQLite | `:name`（SQLite 原生支持命名参数；若最终引擎不支持，退化为 `?`）🟡 |

## 3. 参数识别

- ✅ 执行器参数不进绑定；绑定参数按名字对应占位符。
- 🟡 当前识别规则：参数类型为 `&Pool<...>`、`&Connection<...>`、`&mut Transaction<...>` 的是执行器；其余是绑定参数（核心类型名在实现时确定）。
- ❓ 是否需要显式属性（如 `#[executor]`）来消除歧义。

## 4. 返回值映射（✅）

| 返回类型 | 行为 |
| --- | --- |
| `Result<Vec<T>, E>` | 取所有行，`T: Deserialize<'_>` |
| `Result<Option<T>, E>` | 0 或 1 行，`T: Deserialize<'_>` |
| `Result<T, E>` | 恰好 1 行；0 行 → `Error::NotFound`，`T: Deserialize<'_>` |
| `Result<(), E>` | 执行语句，丢弃结果 |
| `Result<ExecResult, E>` | 执行语句并返回受影响行数 |
| `Result<i64, E>` | 单列单值查询（如 `SELECT count(*)`），`i64` 是单列 `Deserialize` 的标量特例 |

- ✅ `u64` 不用来表示受影响行数（避免与 `count(*)` 的 `i64` 混淆）。
- ✅ `E` 必须实现 `From<ring_orm::Error>`；宏生成的代码把内部错误转换为 `E`。
- ✅ 标量类型（如 `i64`）按单列映射实现 serde 的 `Deserialize`。
- ✅ 列匹配规则：行解码按**列名**匹配字段（`#[column = "..."]` 名字优先，否则字段名）；标量按单列
  取第一列。`#[Query]` 查询的列顺序可以与结构体字段顺序不同；SQL 返回的额外列忽略。
- ✅ 被反序列化的结构体必须实现 `Default`：解码从 `Default::default()` 出发按列名填充映射字段；
  `#[skip]` 字段不参与映射，构造时取其 `Default` 值。
- 🟡 缺少映射字段所需列时返回错误（不静默保留 `Default` 值）；类型不符 → 返回错误。

## 5. 生成行为（示意）

宏在编译期做：

1. 解析 SQL 字面量，抽取出占位符及其顺序；
2. 找到执行器参数与绑定参数；
3. 校验占位符与参数名；
4. 生成“方言渲染 + 参数绑定 + 按返回类型取行”的函数体。

具体生成的执行器调用形式在 `ring-orm-db` 的执行 API 定稿后决定。

## 6. 待确认

- ❓ 在 `schema-build` 模式下，是否顺带把 `#[Query]` 的 SQL 拿到数据库校验（列是否存在、类型是否匹配），类似 sqlx 的编译期检查？当前只定义了 Model schema 同步。
- ❓ 是否支持在 `impl` 块的方法上使用（泛型函数已确认支持，见 §1.1）。
- ❓ 参数未全部使用时是否报错（当前建议报错）。
- ❓ 缺少映射字段所需列时的行为：返回错误（当前默认）还是保留 `Default` 值。
- ❓ `Result<T, E>` 中 `T` 为 `()` / `ExecResult` 的特判方式（按类型路径识别，类型别名会失效），
  以及是否允许泛型 `T` 实例化为这些类型。
