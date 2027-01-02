# 模型查询构建器

状态：条件语义、`when_*` / `or_when_*` / `and` / `or`、子查询的等价 SQL ✅ 已确认；标注 🟡 / ❓ 的见各节。

## 1. 形状

```rust
let users: Vec<User> = User::model()
    .when_name_eq("a")
    .when_id_lt(10u8)
    .when_id_in([1u8, 2, 3])
    .or_when_name_like_suffix("sdf")
    .and(|q| {
        q.when_name_eq("x")
            .or_when_id_eq(2)
    })
    .when_name_is_not_null()
    .order_by_id_desc()
    .limit(50)
    .fetch_all()
    .bind(&pool)
    .await?;
```

- ✅ 构建器方法都是 `self -> Self` 链式调用。
- ✅ 终端 `fetch_all()` / `fetch_one()` / `fetch_optional()` 返回待执行对象；`.bind(&pool).await` 时才知道方言并渲染 SQL。
- ✅ 构建器与数据库无关；方言在 `bind(&pool)` 时确定。
- ✅ `when_*` 方法名由派生宏生成。
- ✅ 构建器、`Model` 元数据与数据库无关：同一个 `Model` 可在多个数据库复用；`bind(&pool)` 时由
  `Pool<D>` 的 `D`（驱动 / 方言类型）确定方言与类型映射。

## 2. 条件

### 2.1 方法家族与组合（✅）

| 方法 | 等价语义 |
| --- | --- |
| `when_<field>_<op>` | `AND <字段条件>` |
| `or_when_<field>_<op>` | `OR <字段条件>` |
| `and(closure)` | `AND ( 组内条件 )` |
| `or(closure)` | `OR ( 组内条件 )` |

- ✅ `when_*` = and 字段条件；`or_when_*` = or 字段条件；单独的 `and` / `or` 函数做**括号范围**。
- 例子：

  ```rust
  .when_user_name_like_suffix("sdfgwefw")
  .or_when_user_name_like_suffix("sdfwegwfe")
  ```

  等价于：

  ```sql
  user_name LIKE 'sdfgwefw%' OR user_name LIKE 'sdfwegwfe%'
  ```

  ```rust
  .and(|q| {
      q.when_user_name_like_suffix("sdfgwefw")
       .or_when_user_id_eq(1)
  })
  ```

  等价于：

  ```sql
  AND (user_name LIKE 'sdfgwefw%' OR user_id = 1)
  ```

  ```rust
  .or(|q| {
      q.when_user_name_like_suffix("sdfgwefw")
       .when_user_id_eq(1)
  })
  ```

  等价于：

  ```sql
  OR (user_name LIKE 'sdfgwefw%' AND user_id = 1)
  ```

- ❓ 分组闭包的签名：暂按 `FnOnce(Self) -> Self` 记录；是否要 `&mut Self` 风格？
- ❓ 链式混用 `when_*` 与 `or_when_*` 时的优先级：按 SQL 默认（AND 高于 OR），还是按调用顺序左结合/自动加括号？
- ❓ 第一个条件使用 `or_when_*` 时的行为。
- ❓ 是否需要嵌套分组（组内再 `and`/`or`）。

### 2.2 运算符集合（✅）

| SQL | 方法后缀 | 参数 | 子查询变体 |
| --- | --- | --- | --- |
| `=` | `eq` | 1 个值 | `eq_subquery` |
| `<>` | `ne` | 1 个值 | `ne_subquery` |
| `>` | `gt` | 1 个值 | `gt_subquery` |
| `>=` | `ge` | 1 个值 | `ge_subquery` |
| `<` | `lt` | 1 个值 | `lt_subquery` |
| `<=` | `le` | 1 个值 | `le_subquery` |
| `BETWEEN` | `between` | 2 个值 | — |
| `IN` | `in` | 集合 | `in_subquery` |
| `IS NULL` | `is_null` | 无 | — |
| `IS NOT NULL` | `is_not_null` | 无 | — |
| `LIKE 'value%'` | `like_suffix` | 1 个值 | — |

- ✅ `like_suffix`：`when_user_name_like_suffix("abc")` 渲染为 `user_name LIKE 'abc%'`；值是绑定参数，`%` 在绑定值上追加（不是 SQL 拼接）。
- ✅ `is_null` / `is_not_null` 只对 `Option<T>` 字段生成。
- ✅ `!=` 与 `<>` 统一暴露为 `ne`。
- ✅ 子查询变体先覆盖 `eq/ne/gt/ge/lt/le/in`；未来可扩展。
- ✅ 同一运算符集合生成 `or_when_*` 版本。
- ❓ 是否需要 `like_prefix` / `like_contains` / `not_like`；`like_suffix` 的值里出现 `%`、`_` 时是否转义。
- ❓ `or_when_*_subquery` 是否存在（当前只记录了 `when_*_subquery`）。

### 2.3 参数与类型（✅）

- 参数接受 `T: Into<字段类型>`：

  ```rust
  pub fn when_name_eq<T: Into<String>>(self, value: T) -> Self;
  pub fn when_id_lt<T: Into<u8>>(self, value: T) -> Self;
  pub fn when_id_in<I, T>(self, values: I) -> Self
  where
      I: IntoIterator<Item = T>,
      T: Into<u8>;
  pub fn when_id_between<L, R>(self, low: L, high: R) -> Self
  where
      L: Into<u8>,
      R: Into<u8>;
  ```

- 强类型：`when_id_lt("1")`（字段是 `u8`）编译失败。
- 空 `IN` 不在构建期拒绝，在**执行**阶段返回 `Error`（需要新增错误变体），不 panic。
- 🟡 `when_*` 无条件添加条件；需要可选条件时调用方在 Rust 侧决定是否链式调用。
- ❓ `when_x_eq_opt(Option<T>)` 一类自动跳过的写法是否需要。

### 2.4 渲染示例

（PostgreSQL 方言，编号示意）

```sql
SELECT "id", "display_name", "bio" FROM "users"
WHERE "display_name" = $1
  AND "id" < $2
  AND "id" IN ($3, $4, $5)
  AND "display_name" IS NOT NULL
ORDER BY "id" DESC
LIMIT 50
```

## 3. 子查询

### 3.1 形式（✅）

```rust
User::model()
    .when_id_lt_subquery(|parent_id| {
        Order::model()
            .select_user_id()
            .when_user_id_eq(1)
            .belong_to_model(parent_id)
    })
```

等价 SQL（按维护者给出的语义）：

```sql
SELECT * FROM "user"
WHERE "id" > (
    SELECT "user_id" FROM "order"
    WHERE "user_id" = $1
)
```

- ✅ 闭包参数是**父字段的 `&mut`**（概念名 `FieldRef<'_, T>`），携带父表名、父列名、字段类型。
- ✅ 闭包必须显式调用 `.select_<field>()`，且只选一列。
- ✅ 父字段由方法名决定（`when_id_...` 使用 `user.id`）。
- ✅ `belong_to_model(parent_field)` 不需要关系属性，只绑定父字段。
- ⚠️ 按上面的等价 SQL，**`belong_to_model(parent_id)` 没有产生任何额外 WHERE 条件**；如果它应该生成关联条件，第一条 SQL 还需要 `AND "order"."user_id" = "user"."id"`。这一条待确认（见 §8）。

### 3.2 投影、聚合与分组

- ✅ `select_<field>()`：选择一列（用于子查询投影）。
- ✅ `select_sum_<field>()`、`select_count_<field>()`：聚合投影（维护者示例中出现）。
- ✅ `group_by_<field>()`：按字段分组。
- 示例：`select_sum_amount()` × `when_user_id_eq(1)` × `belong_to_model(parent_id)` 等价：

  ```sql
  SELECT * FROM "user"
  WHERE "id" > (
      SELECT sum("amount") FROM "order"
      WHERE "user_id" = $1
  )
  ```

  带分组时：

  ```rust
  Order::model()
      .select_count_user_id()
      .when_user_id_eq(1)
      .group_by_user_id()
      .belong_to_model(parent_id)
  ```

  等价：

  ```sql
  SELECT "count_user_id" FROM "order"
  WHERE "user_id" = $1
  GROUP BY "user_id"
  ```

- ❓ 聚合函数范围（`sum` / `count` / `avg` / `min` / `max` / distinct）、方法命名规则。
- ❓ 聚合结果的 Rust 类型：`count` → `i64`，`sum(int)` → `Option<i64>` 之类；与父字段类型对齐时是否允许数值族兼容。
- ❓ `group_by_*` 的具体 SQL 形式与多字段分组。

### 3.3 必须单列（✅ 语义）

- 标量子查询只能选一列。`select_sum_amount().select_count_user_id()` 这种写法和对应 SQL 不合法，不能通过。
- 后端数据库本身会拒绝该 SQL（PostgreSQL 报“subquery must return only one column”）；我们预期在编译期就阻止（`select_*` 返回的标量查询类型不再暴露第二个 `select_*`）。
- ❓ 如果你希望它先能编译、到运行期才由数据库报错，请明确；当前记录为编译期阻止。

### 3.4 类型对齐

- 子查询选出的标量类型必须与父字段类型对齐，否则编译失败。
- ❓ 是否允许数值族互相兼容（如 `u8` 与 `u32`、`u8` 与聚合后的 `i64`）？当前待定；若按聚合示例（`sum` 结果、`count` 结果）来看很可能需要数值族兼容。
- ❓ NULL 语义：聚合结果/可空列与父字段比较时，类型检查是否只看“基础类型”而不看可空性。

## 4. 排序与分页（🟡）

- `order_by_<field>_asc()` / `order_by_<field>_desc()`；
- `limit(n)` / `offset(n)`；
- 不提供字符串版本（例如 `order_by("name desc")`），避免运行时 SQL 片段。

## 5. 终端与错误

| 终端 | 结果 |
| --- | --- |
| `fetch_all()` | `Result<Vec<User>>` |
| `fetch_one()` | 恰好一行；0 行 → `Error::NotFound`（已新增变体） |
| `fetch_optional()` | `Result<Option<User>>` |

- 🟡 终端在 `.bind(&pool).await` 时渲染并执行。
- `NotFound` 已新增；仍待新增的错误变体（至少）：`EmptyInSet { field }`；完整清单随实现补。
- ❓ 是否提供 `count()` / `exists()` / `delete()` / `update()` / `select for update`：见 [model-crud.md](model-crud.md)。

## 6. 安全性

- 标识符（表名、列名）全部来自编译期元数据，不来自运行时字符串。
- 值全部参数绑定；占位符由方言按位置编号。
- 没有公开的“拼接 SQL 片段”的构建器方法。

## 7. 待确认（汇总）

1. `belong_to_model(parent_id)` 是否确实不产生关联条件（当前按等价 SQL 记录为“不产生”）。
2. `select_sum_amount().select_count_user_id()`：编译期阻止还是运行期数据库报错。
3. `and` / `or` 分组闭包签名；混用 AND/OR 的优先级。
4. 聚合函数范围与结果类型；数值族兼容规则。
5. `or_when_*_subquery`、`like_*` 其他变体、通配符转义。
6. `group_by_*` 与 `select_*` 在构建器里的完整组合规则。
