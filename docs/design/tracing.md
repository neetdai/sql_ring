# 可观测性（tracing）

状态：可选 feature 与记录范围 ✅ 已确认；细节 ❓。
实现：日志门面 `crates/db/src/log/` 始终编译，feature `tracing` 默认关闭（2027-01-02 落地，见第 5 节）。

## 1. 已确认

- ✅ `tracing` 做成**可选 feature**。
- ✅ 记录范围（维护者列举）：连接池的连接情况、心跳情况、主从情况、事务情况、SQL 语句等。

## 2. 计划覆盖的点

| 组件 | 事件 / span | 建议字段（草案） |
| --- | --- | --- |
| 连接池 | acquire / release / create / close / timeout / exhausted | 池标识、等待耗时、连接 id、空闲数、使用数 |
| 心跳 | 探测开始 / 成功 / 失败 / 耗时 | 连接 id、耗时、失败原因 |
| 主从 | 选择主库/从库、切换、故障 | 目标角色、目标地址（脱敏）、选择原因 |
| 事务 | begin / commit / rollback / savepoint | 事务 id、状态、耗时 |
| SQL | 开始 / 完成 / 失败 / 耗时 / 返回行数 | SQL 文本、语句类型、耗时、行数 |

## 3. 敏感信息

- 不记录密码与任何连接凭据。
- SQL 语句的**文本**与**参数值**是否记录、如何脱敏，尚未定；默认建议不记录参数值，或做成显式开关。

## 4. 待确认

- ❓ 各事件的日志级别（error / warn / info / debug / trace）划分。
- ❓ SQL 文本与参数值是否记录；如果需要，脱敏规则是什么。
- ❓ 慢查询阈值、耗时字段、`target` / span 命名约定。
- ❓ “主从情况”只是记录当前连接的读写角色，还是意味着需要**读写分离路由**功能（主库写、从库读）。后者是新的功能范围，需要单独设计。
- ❓ tracing 的 feature 是否只转发到 `tracing` crate，还是同时支持 `log`。

## 5. 当前实现（2027-01-02）

- 日志门面位于 `crates/db/src/log/`，**始终编译**。feature `tracing` 由 `ring-orm-db` 定义，
  驱动与门面只转发同名 feature；默认关闭，仅转发到 `tracing` crate。
- 开启 feature 时，门面把调用转发到 `tracing` 并记录事件；关闭时所有入口为空操作（不格式化、
  不产生事件），调用方无需 `#[cfg]`，也不引入直接的 `tracing` 依赖。
- 入口分两类：等级方法 `trace` / `debug` / `info` / `warn` / `error`（target 为 `ring_orm`）；
  结构化事件子模块 `pool` / `heartbeat` / `replica` / `transaction` / `sql`（target 为
  `ring_orm::<组件>`），覆盖第 2 节表格的事件；`pool::create_failed` 是对“启动 / 心跳补足
  创建连接失败要记录日志”的补充入口。
- 结构化事件的级别暂按：常规路径 `DEBUG`，失败 / 超时 `WARN`，主从切换 `INFO`。
- 耗时字段统一为毫秒（`elapsed_ms` / `waited_ms`，超过 `u64::MAX` 时饱和）；失败字段名为
  `error`；SQL 文本与语句类型分别为 `sql` / `statement_type`，**不记录参数值**。
- 主从事件的 `addr` 由调用方传入脱敏后的地址。
- 第 4 节待确认问题仍开放；调整级别 / 字段 / target 时同步更新模块文档与
  `crates/db/tests/log.rs`。
