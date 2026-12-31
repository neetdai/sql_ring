# SQLite 驱动：文件格式解析层

状态：文件格式解析层的范围与分层 ✅ 已实现（2026-12-31）；引擎、VFS、连接与执行模型仍 ❓。

## 1. 定位

SQLite 不经过网络线协议（✅，见 [protocol.md](protocol.md)）。它的「协议 / 引擎层」由三部分组成：

- **文件格式**：数据库文件头、B-tree 页与单元、溢出页、记录格式、WAL 等；
- **SQL 引擎**：词法/语法分析、执行计划、B-tree 遍历与写入；
- **VFS**：文件与内存数据库的同步存储抽象。

本次实现只覆盖第一部分中的**解析**，放在 `ring-orm-sqlite` 的 `proto` 模块，沿用
PostgreSQL / MySQL 协议层的约定：

- **手写**：不复用 SQLite C 库或第三方解析库（✅，见 [README.md](README.md)）；
- **sans-io**：不打开文件、不创建线程、不依赖 compio；调用方提供页字节；
- **零拷贝**：页、单元、记录、文本/二进制值都借用调用方缓冲；解析时只做校验；
- **不 panic**：所有格式错误返回 `ring_orm_db::Error::Protocol`。

## 2. 已实现范围

| 模块 | 内容 |
| --- | --- |
| `header` | 100 字节数据库头：魔数、页大小（含 `1 → 65536` 编码）、读写版本、保留字节、payload 分数、schema 格式、文本编码、版本号等；校验全部固定不变量 |
| `varint` | SQLite 1–9 字节大端 varint 解码 |
| `page` | 四类 B-tree 页（表/索引 × 叶子/内部）的页头、单元指针数组校验；第 1 页 B-tree 头偏移 100 |
| `cell` | 四类单元：载荷大小、rowid、左子页、本地载荷、首个溢出页、消耗字节数 |
| `payload` | 本地载荷阈值公式（表叶子 / 索引）、溢出页数量计算、单个溢出页解码 |
| `record` | 记录头大小、serial type、全部标量类型（NULL / 1–8 字节整数 / float / text / blob） |

尚未实现（留给后续）：

- B-tree 搜索/遍历与溢出页链的完整装配（当前只解码单元给出的首个溢出页，链由调用方遍历）；
- `sqlite_schema` 的语义化解析（当前由调用方用 `Record` 读取）；
- WAL 文件与 WAL 帧解析、freelist 链、空闲块；
- 写入路径与页面编码；
- 纯 Rust SQL 引擎、VFS、同步执行线程适配、连接、类型映射、方言；
- 行视图 `RowSet` 与核心层 trait 的对接。

## 3. 关键约定

- **文本编码**：`Value::Text` 返回数据库编码下的原始字节；编码由 `DatabaseHeader::text_encoding`
  给出（UTF-8 / UTF-16LE / UTF-16BE），转成 `str` 由调用方按编码处理。
- **INTEGER PRIMARY KEY**：SQLite 在记录中把该列存为 `NULL`，值在单元的 rowid 字段中。
- **页大小 65536**：头里存 `1`；B-tree 头中的单元内容区偏移为 0 时同样表示 65536。
- **rowid**：按有符号 64 位解释（varint 的位模式做补码转换）。
- **payload 拆分**：按 SQLite 官方公式计算本地载荷；`M`/`X`/`K` 的计算在 `payload` 模块集中实现并测试。

## 4. 测试

- 内存构造的页/单元/记录覆盖：各类标量、负整数符号扩展、varint 边界、四类页与单元、
  本地载荷阈值、溢出页指针、畸形输入（截断、未知页类型、非法指针、保留 serial type、body 长度不符）。
- 一个 1 KiB 的真实 SQLite 数据库夹具（page_size 512，SQLite 3.41.2 生成）验证：
  数据库头、第 1 页 `sqlite_schema` 记录、第 2 页用户表记录。

## 5. 待确认

1. ❓ 纯 Rust SQL 引擎的最终选型（自研还是引入纯 Rust 实现），以及词法/语法解析的边界。
2. ❓ VFS 与同步执行适配：每连接一个工作线程，还是共享 blocking 执行器（见 [connection.md](connection.md) §6）。
3. ❓ 溢出页链装配 API：由解析层提供回调式装配，还是由上层 B-tree 读取器负责。
4. ❓ 写入路径、WAL 解析与 checkpoint 是否在同一 `proto` 模块，还是拆成独立模块/crate。
5. ❓ 事务模式（`DEFERRED` / `IMMEDIATE` / `EXCLUSIVE`）与 SQLite 能力查询的公共 API。
