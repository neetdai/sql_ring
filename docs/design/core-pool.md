# 连接池、连接与事务（核心层）

状态：核心决策 ✅ 已确认（维护者，2026-12-24）；标 ❓ 的细节待补。

## 1. 命名与边界

- 项目正式名称与包名为 `ring-orm`（核心 `ring-orm-db`、PostgreSQL 驱动 `ring-orm-postgresql`）。
- `Driver` / `Connection` / `Transaction` 的结构与 trait 形态参考 `sqlx` 的对应设计；
  核心层保持驱动无关，具体数据库实现放在各自驱动 crate 中。
- `Pool<D>` 的类型参数 `D` 是**驱动 / 方言类型**。
- `Model` 元数据与方言无关：同一个 `Model` 可以在多个数据库复用（例如既用于 PostgreSQL 又用于
  SQLite）；方言在 `bind(&pool)` 时才由 `Pool<D>` 的 `D` 确定（见 [model-derive.md](model-derive.md)）。

## 2. `Pool<D>`：线程本地连接池

- `Pool<D>` 是 **local thread pool**：生命周期与创建它的线程绑定，**不能跨线程使用或移动**（`!Send`）。
- 配置中的连接池数量均表示**单线程**连接池的数量；需要多核并发时，每线程各自创建 `Pool<D>`。
- 该约束与 compio 的 thread-per-core 模型一致，不通过 `Arc<Mutex<_>>` 等方式跨线程共享连接池。

### 2.1 连接分类与配置（✅）

池中的连接分为两类：**常驻连接**与**临时连接**，由三个数量配置描述：

| 配置字段 | 含义 |
| --- | --- |
| `min_idle_size`（最小常驻数量） | 程序启动时预先创建的常驻连接数量；常驻连接基本稳定在池中 |
| `max_idle_size`（最大常驻数量） | 常驻连接数量的上限；常驻连接会按实际使用情况从最小常驻数量动态增长到该上限 |
| `max_usable_size`（最大可使用数量） | 常驻连接与临时连接的总数量上限（空闲 + 使用中）；`= 最大常驻数量 + 最大临时数量` |
| 排队等待超时（字段名待定） | 达到最大可使用数量且无空闲连接时，获取连接的最长排队等待时间 |

- **常驻连接**：程序一开始生成最小常驻数量，之后根据实际情况动态增加连接数量，直到达到最大常驻数量；
  这部分连接基本稳定在池中。
- **启动失败**：启动时创建最小常驻连接失败 → 返回错误，并记录日志（开启日志 feature 时）。
- **临时连接**：当池中没有空闲连接、且常驻连接数已达最大常驻数量时，在最大可使用数量的余量内新建，
  仅供当前借用使用；使用完毕后按 2.3 处理，不长期保留。

### 2.2 获取连接（✅）

| 情况 | 行为 |
| --- | --- |
| 池中有空闲连接 | 从池中 pop 出一个未被借用的（空闲且有效）连接交给调用方 |
| 无空闲连接，且常驻连接数 < 最大常驻数量 | 新建一条连接（常驻扩容），交给调用方；归还后留在池中成为常驻连接 |
| 无空闲连接，常驻连接数已达最大常驻数量，且总连接数 < 最大可使用数量 | 新建一条**临时连接**交给调用方使用 |
| 无空闲连接，且总连接数已达最大可使用数量 | 排队等待，最长等待“排队等待超时”配置的时间：期间获取到空闲连接则返回该连接；超时则返回**池耗尽错误**，并在开启日志 feature 时记录该错误 |

- “总连接数”指常驻连接与临时连接数量之和（包含空闲与使用中的连接）。

### 2.3 归还连接（✅）

连接使用完毕后：

- **常驻连接** → `push_head` 放回池中（最近归还的连接优先被复用）。
- **临时连接**：
  - 当前常驻连接数量（即池中常驻连接数）已达**最大常驻数量** → drop 该临时连接并关闭底层连接；
  - 常驻连接数量未达最大常驻数量 → `push_head` 放回池中，转为常驻连接（常驻数量随之增长）。
- 归还必须是同步动作，不阻塞、不做 I/O（与线程模型和 RAII guard 的 `Drop` 语义一致）。

### 2.4 心跳维护（✅）

- `Pool<D>` 持有一个定时器，定时从池中 pop 出**空闲连接**并执行心跳检查。
- 连接已失效 / 检查失败 → 直接 drop 并关闭，不再放回池中。
- 检查通过 → `push_head` 放回池中。
- 剔除失效的常驻连接后，尝试**补足到最小常驻数量**；补足失败 → 记录日志并返回错误。
- 健康检查使用驱动 `Connection` 提供的最轻往返探测（PostgreSQL 为 `SELECT 1` 一类）。

### 2.5 事务中连接异常断开（✅）

处于事务中的连接如果因异常原因与数据库断开：

- 该连接直接进入 drop，**不再返回池中**；
- 向上抛出错误，由调用方处理。

### 2.6 数据结构与 RAII guard（✅ 方向 / 🟡 细节）

连接以 **RAII guard** `PoolConnection<D>` 的形式暴露给调用方；`PoolConnection` 的 `Drop` 同步完成
“归还到池中或关闭连接”，`Connection<D>` 的 `Drop` 负责关闭底层连接。维护者给出的结构草案：

```rust
struct Pool<D: Driver> {
    max_usable_size: usize, // 最大可使用数量 = 最大常驻数量 + 最大临时数量
    max_idle_size: usize,   // 最大常驻数量
    min_idle_size: usize,   // 最小常驻数量
    ring: VecDeque<PoolConnection<D>>, // 常驻连接池
    temp_connections: HashSet<PoolConnection<D>>, // 临时连接池
}

struct PoolConnection<D: Driver> {
    connection: Connection<D>,
    last_used: Instant,
}

impl<D> Drop for PoolConnection<D> {
    fn drop(&mut self) {
        // 如果池中有空余位置，连接归还到池中
        // 否则连接关闭
    }
}

struct Connection<D: Driver> {
    // 连接的具体实现
}

impl<D> Drop for Connection<D> {
    fn drop(&mut self) {
        // 关闭连接
    }
}
```

- ✅ `PoolConnection<D>` 是对外暴露的 RAII guard：持有 `Connection<D>` 与 `last_used: Instant`。
- ✅ `PoolConnection::drop` 不 `await`、不阻塞：池中有空余位置则同步归还到池中，否则关闭连接
  （最终由 `Connection::drop` 关闭底层连接）。
- ✅ `Connection::drop` 负责关闭底层数据库连接。
- ✅ `Pool<D>` 用 `ring: VecDeque<PoolConnection<D>>` 保存常驻连接，
  用 `temp_connections: HashSet<PoolConnection<D>>` 跟踪临时连接。
- 🟡 实现时需按 Rust 所有权规则细化（见 2.7 第 4–6 条）：`Drop` 中如何访问池、如何安全取出
  `connection` 字段、以及池内记录与对外 guard 是否需要区分类型。

### 2.7 待细化（❓）

1. **配置默认值与校验**：`min_idle_size` / `max_idle_size` / `max_usable_size` 字段名已给出；
   等待超时字段名（如 `acquire_timeout`）及三者默认值、校验规则（`min ≤ max_idle ≤ max_usable`）待定。
2. **等待队列调度细节**：多个等待者的唤醒顺序（FIFO / 公平性）、超时计时起止、池耗尽错误携带字段
   （现有 `Error::PoolExhausted { waited_ms }` 是否满足）。
3. 心跳定时器的配置项（间隔、超时等）与默认值尚未定；补足最小常驻失败后的重试时机
   （是否在下个心跳周期重试）。
4. **`PoolConnection::drop` 如何访问池**：草案结构中未包含池引用 / 句柄；需要确定是持有
   `&'pool Pool<D>`（配合内部可变性）、`Rc<RefCell<PoolInner<D>>>` 还是其他方式，以及其生命周期
   与事务句柄 `Connection::Transaction<'_>` 的关系。
5. **安全实现 `Drop`**：实现了 `Drop` 的类型不能把字段移出；需要确定用 `Option<Connection<D>>`
   等方式取出连接，并明确池内 `ring` 中的 `PoolConnection` 与对外 guard 是否应区分类型，
   避免 `Pool` 销毁时 `Drop` 重入归还到正在销毁的池。
6. **`temp_connections` 的所有权与标识**：调用方持有临时连接的 guard 期间，集合如何跟踪它、
   guard 如何区分常驻 / 临时连接并决定归还或关闭，需要细化。
7. **`last_used` 的时间源**：使用哪种单调时钟 / 可注入时钟，以及是否用于空闲淘汰等逻辑。
8. 心跳执行期间与其他操作的交错顺序（timer 与业务读取同一空闲队列的调度细节）待实现时明确。

## 3. 事务：闭包控制生命周期

核心层**不单独提供** `begin` / `commit` / `rollback` 公开方法；事务由闭包控制整个生命周期。
2027-01-01 起，底层入口是 `Connection::begin_transaction`；`PoolConnection` 是池纳管连接上的
转发入口（原 2026-12-31 约定的 `PoolConnection::transaction` 保留为转发层，语义不变）：

- 闭包返回 `Ok(T)` → 提交事务并返回 `Ok(T)`；
- 闭包返回 `Err(E)` → 回滚事务并返回 `Err(E)`；
- 开启事务 / 提交 / 回滚本身的错误向上传播；
- 闭包参数是 `&mut Self::Transaction<'a>`；事务句柄持有连接借用，`&mut Transaction` 实现
  `Executor`，其生命周期与开启它的连接借用绑定，**不能跨线程使用**（`!Send`）；
- 用户拿不到事务的所有权；`Transaction::commit(self)` / `rollback(self)` 按值消费句柄，不能从
  闭包参数手动调用；
- 闭包直接包含事务上下文（guard 的职责），`begin_transaction` / `transaction` 不返回单独的 guard；
- 事务中的连接异常断开时按 [2.5](#25-事务中连接异常断开) 处理：连接直接 drop，不回流到池中。

接口形态如下（✅ 已由维护者确认；2027-01-01 入口收敛到 `Connection::begin_transaction`；
`PoolConnection::transaction` 后续以相同闭包语义转发）：闭包内部需要 `await` 异步查询，
因此使用 `AsyncFnOnce`；`E: From<Error>` 使池/连接错误可以通过 `?` 转换到调用方错误类型。
下面只展开 `Connection` 的事务部分：

```rust
pub trait Connection: Sized {
    type Transaction<'a>: Transaction<'a, Connection = Self> + 'a where Self: 'a;

    async fn begin_transaction<'a, T, E, F>(&'a mut self, f: F) -> Result<T, E>
    where
        F: for<'b> AsyncFnOnce(&'b mut Self::Transaction<'a>) -> Result<T, E>,
        E: From<Error>,
    {
        let mut transaction = <Self::Transaction<'a> as Transaction<'a>>::begin(self)
            .await
            .map_err(E::from)?;
        match f(&mut transaction).await {
            Ok(value) => {
                <Self::Transaction<'a> as Transaction<'a>>::commit(transaction)
                    .await
                    .map_err(E::from)?;
                Ok(value)
            }
            Err(error) => {
                <Self::Transaction<'a> as Transaction<'a>>::rollback(transaction)
                    .await
                    .map_err(E::from)?;
                Err(error)
            }
        }
    }
}
```

> 示意：`Transaction` 的 `begin` / `commit` / `rollback` 是驱动与核心层的内部能力，不由
> `Connection` / `PoolConnection` / `Pool` 作为裸方法公开；由闭包统一决定提交或回滚，调用方
> 不会漏写。`Connection::begin_transaction` 的实际签名与错误转换以
> `crates/db/src/traits.rs` 为准；trait 分层与执行模型见 [core-traits.md](core-traits.md)。

### 3.1 待细化（❓）

1. 闭包返回 `Err` 且 `rollback()` 本身也失败时，向上返回原始业务错误还是回滚错误。
2. 闭包内 `panic` 时事务连接如何处理（不得以脏状态回流，需明确 drop / 毒化语义）。
3. 嵌套事务 / savepoint 是否支持待定。
4. `Pool` 层是否保留自动获取连接的事务便捷入口（如 `Pool::transaction`）待定；当前底层入口为
   `Connection::begin_transaction`，`PoolConnection::transaction` 作为转发层待实现。
