# PostgreSQL 客户端

状态：目标与范围、协议层实现路线 ✅；协议细节与取舍 ❓。

## 1. 目标

1. 建立普通连接与 TLS 连接；
2. 客户端认证；
3. 消息发送与回复的序列化。

补充：还需要连接状态机、类型映射、错误与通知处理、取消/超时、扩展查询协议等，才能被上层 ORM 使用。

### 1.1 实现路线（✅）

- 协议层**手写实现**（PostgreSQL 以及后续 MySQL / SQLite 等均如此），不复用 `postgres-protocol` /
  `postgres-types` 等第三方协议或类型库。
- 协议层是 **sans-io + 零拷贝** 的，并且与 IO 层分开实现，详见 [protocol.md](protocol.md)。
- 类型映射自研；行解码使用 serde 的 `Deserialize`，核心在 `row.rs` 把 `RowView` 适配为
  serde map（见 [query-attribute.md](query-attribute.md)）。
- IO 层基于 compio 完成式读写，缓冲按值传入并随 `BufResult` 返回。

## 2. 已识别的必要组件

| 组件 | 说明 |
| --- | --- |
| 帧层（增量编解码） | 处理半包/粘包、长度校验；无 IO 也能单测（M0） |
| 连接状态机 | `Startup → Authenticating → Ready → InTransaction → FailedTransaction → Broken` |
| 启动与认证 | `StartupMessage`、`SSLRequest`、`Authentication*`、SCRAM-SHA-256 |
| 异步消息 | `NoticeResponse` / `NotificationResponse` / `ParameterStatus` 可在任意时刻到达 |
| 会话参数 | `client_encoding`、`DateStyle`、`TimeZone`、`integer_datetimes` 等 |
| 错误 | `ErrorResponse` 的 SQLSTATE 等字段结构化 |
| 类型系统 | OID ↔ Rust 类型、text/binary 结果格式、NULL 语义 |
| 取消与超时 | `CancelRequest` 需要另开连接并携带 `BackendKeyData` 的 pid + secret；drop future 不等于取消 |
| 扩展查询 | `Parse/Bind/Describe/Execute/Sync` 流水线；语句复用 |
| 断连处理 | EOF / 非法帧 → `Broken`，连接不回流 |

## 3. compio 约束（实测 compio 0.19.2 / compio-tls 0.10.0）

- TLS 升级：`TlsConnector::connect(domain, stream)` 拿走 stream 所有权；`SSLRequest` 必须先精确读 1 字节再决定是否升级。
- `TlsStream` / `TlsConnector` 都是 `!Send`：连接与连接器都留在创建它们的线程，每线程自建。
- `TlsStream` 公开 API 只有 `negotiated_alpn()`，**没有 `peer_certificate()`**：`tls-server-end-point` channel binding 无法通过公开 API 获取服务端证书 → SCRAM-SHA-256-PLUS 做不了（除非自定义 verifier hack / 上游 issue）。
- `MaybeTlsStream` 可用于 plain/TLS 二选一（`sslmode=prefer`）。
- 读写是完成式 IO：buffer 按值传入、结果以 `BufResult` 返回；协议读层采用累积缓冲 + 状态机。
- 超时用 `compio::time::timeout`；`CancelToken` 只能取消本地操作，服务端取消需 `CancelRequest`。

## 4. 协议参考

| 项 | 值 |
| --- | --- |
| 协议版本 3.0 | `196608`（`0x00030000`） |
| `SSLRequest` | `80877103`（`0x04D2162F`） |
| `CancelRequest` | `80877102`（`0x04D2162E`） |
| 认证类型 | `0` Ok、`2` KerberosV5、`3` CleartextPassword、`5` MD5、`6` SCM、`7/8` GSS、`9` SSPI、`10` SASL、`11` SASLContinue、`12` SASLFinal |

## 5. 里程碑（草案，🟡）

| 里程碑 | 内容 | 验收 |
| --- | --- | --- |
| M0 | 帧层增量解码器/编码器，纯逻辑、sans-io、零拷贝 | 录制字节流单测：半包、粘包、非法长度 |
| M1 | 明文连接：TCP + Startup + `AuthenticationOk` + `ParameterStatus` | 连真实 PostgreSQL（trust），拿到 `ReadyForQuery` |
| M2 | 简单查询 | `SELECT 1`、错误响应、`CommandComplete` |
| M3 | 认证：MD5、SCRAM-SHA-256（含服务端签名校验） | 密码错、用户不存在、SASLprep 边界 |
| M4 | TLS：SSLRequest 升级、证书校验、`prefer` 回退 | 证书过期/主机名不符必须失败；`disable` 不升级 |
| M5 | 扩展查询协议 | 预处理语句复用、NULL、二进制结果 |

### 5.1 实现进度

- 2026-12-25：协议层已落地在 `crates/postgresql/src/proto`，未拆独立 crate、未引入 `bytes` 等辅助
  crate。当前覆盖：
  - 增量分帧（`frame.rs`）；
  - 后端消息解码（`message.rs` 分发，`auth.rs` / `row.rs` / `detail.rs` 提供校验后的借用视图）；
  - 前端启动包、认证、简单查询、扩展查询与 COPY 消息编码（`encode.rs`）；
  - 线级常量与游标（`wire.rs`）。
- 实现约束：解码零拷贝（字符串与列值借用输入缓冲，容器消息校验后提供零拷贝迭代器）；编码直接写入
  调用方 `Vec<u8>`；协议层 sans-io、不依赖 compio；错误使用 `ring_orm_db::Error::Protocol`。
- 尚未实现：连接状态机、认证算法（MD5 / SCRAM）、TLS 升级、查询执行与类型映射（M1–M5 的其余
  部分）；协议层已覆盖这些流程所需的消息。

## 6. 待确认

- ❓ SCRAM-SHA-256-PLUS / channel binding 是否做（受 compio-tls 限制）。
- ❓ 结果格式：全 text 还是按列 binary。
- ❓ 密码来源：仅配置/URL，还是也支持 `PGPASSWORD` / `.pgpass`。
- ❓ `sslmode=require` 是否校验证书（libpq 的 `require` 不校验证书，`verify-full` 才校验）。
- ❓ v1 类型覆盖范围（`numeric`、数组、`interval`、`range` 等）。
- ❓ 语句缓存是否 v1 就上。
- ❓ 认证方式范围：trust / cleartext / md5 / SCRAM（GSS / SSPI / Kerberos 待定）。
- ❓ TLS 证书根来源与 `sslmode` 各档语义。
