# ring-orm 设计文档

本目录记录各模块的**设计决定**。协作红线、仓库现状与执行规则见仓库根的 [Agent.md](../../Agent.md)。

## 状态标记

| 标记 | 含义 |
| --- | --- |
| ✅ | 已确认：维护者明确同意，可直接作为实现依据 |
| 🟡 | 默认执行：按讨论中的提案记录，尚未被否决；实现时先照此做，可随时推翻 |
| ❓ | 待确认：需要维护者给出方向 |

## 文档

| 文档 | 内容 |
| --- | --- |
| [model-derive.md](model-derive.md) | `#[derive(ring_orm::Model)]`：属性、生成的接口、列元数据与类型映射 |
| [query-builder.md](query-builder.md) | 模型查询构建器：`when_*` / `or_when_*` / `and` / `or`、子查询、排序分页、终端方法 |
| [query-attribute.md](query-attribute.md) | `#[ring_orm::Query]`：SQL 属性宏、占位符、返回值映射 |
| [model-crud.md](model-crud.md) | insert / update / delete / select for update、软删除、钩子、自动时间字段 |
| [schema-sync.md](schema-sync.md) | schema 三档模式：编译期检查 / 运行时检查 / 不检查 |
| [postgresql-client.md](postgresql-client.md) | PostgreSQL 客户端范围、compio 约束、里程碑 |
| [tracing.md](tracing.md) | 可选 tracing feature 与埋点范围 |

## 全局约定

- ✅ **公开 API 不接受运行时 SQL 字符串**。SQL 只来自：`Model` 派生的查询构建器、`#[ring_orm::Query]` 的编译期 SQL 字面量，以及内部协议/迁移代码。
- ✅ 标识符（表名、列名）来自编译期元数据；值一律参数绑定。
- ✅ 生成代码与手写代码都不使用 `unsafe`。
- ✅ 方言差异只在驱动的 `Dialect` / 渲染层处理，构建器本身与数据库无关。
- ✅ SQLite 路线：**纯 Rust**（不引入 SQLite C 库）。
- ✅ schema 三档 feature 挂在 `ring-orm` 上；运行时检查为进程级一次。
- ✅ 运行时 schema 检查通过**自动注册**收集全部 `Model`（A 方案）。
- ✅ 条件支持 `when_*`（AND）、`or_when_*`（OR）、`and(组)` / `or(组)`（括号）和 `like_suffix`。
- ✅ `tracing` 做成可选 feature。

## 待确认问题汇总

1. ❓ `belong_to_model(parent)` 是否确实不产生 SQL 关联条件（当前按维护者给出的等价 SQL 记录为“不产生”）。
2. ❓ 标量子查询多列：编译期阻止（当前）还是运行期由数据库报错。
3. ❓ `and` / `or` 分组闭包签名；混用 `when_*` 与 `or_when_*` 时的优先级。
4. ❓ schema 三档 feature 的 Cargo `default`：`["schema-runtime"]` 还是全部不默认。
5. ❓ `schema-build` 唯一环境变量名：`RING_ORM_DATABASE_URL` 还是 `DATABASE_URL`。
6. ❓ `when_*` 是否需要在参数为 `None` 时跳过条件（当前默认不跳过）。
7. ❓ 聚合函数范围与结果类型、数值族兼容规则。
8. ❓ CRUD / 软删除 / 钩子 / 自动时间字段 / select for update 的 API 形态（见 [model-crud.md](model-crud.md)）。
9. ❓ 运行时 schema 自动注册的具体实现（如 `inventory` 一类）与失败缓存策略。
10. ❓ “主从情况”是否意味着需要读写分离路由；tracing 是否记录 SQL 参数值（见 [tracing.md](tracing.md)）。
11. ❓ 编译期 schema 检查是否顺带校验 `#[Query]` 的 SQL（当前只包含 Model 表结构）。
12. ❓ `or_when_*_subquery` 是否存在；`like_*` 其他变体与通配符转义。
