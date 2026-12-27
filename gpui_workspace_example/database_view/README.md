# 数据库浏览器

使用 Tokio、Tantivy、SurrealKV、RocksDB、Turso、SQLx / SQLite、Fjall、GPUI、GPUI Kit 和 GPUI Router 构建的桌面示例。顶部按数据库切换，每个数据库有独立的概览和数据子页面；切换数据库或子页面会保留各自的搜索条件和页码。

```sh
cargo run -p database_view
```

六个数据库独立初始化、查询和显示错误；其中一个初始化失败时，其他数据库仍可使用。后台任务负责存储打开、数据扫描及索引查询，避免阻塞界面。

## Tantivy

入口为 `/tantivy`。启动后由 Tokio 的阻塞线程池并行创建三个独立的内存索引，分别写入 36 条图书、30 条商品和 42 条日志。窗口先显示加载状态，索引就绪后自动加载数据。退出后内存数据释放，下次启动重新生成。

- **数据概览**：显示索引数量、记录数量和各集合的入口。
- **图书 / 商品 / 日志**：对应 `/tantivy/books`、`/tantivy/products`、`/tantivy/logs`，展示各自 schema 的字段，支持模糊前缀检索、字段检索和分页，每页 15 条。
- **索引 Schema**：`/tantivy/schema` 查看字段类型以及实际的 indexed、stored、fast 配置。

原来的 `/books`、`/products`、`/logs`、`/schema` 地址会重定向到对应的 Tantivy 子页面。

输入搜索词后延迟 200ms 查询，也可以回车或点击“搜索”立即提交。清空输入显示全部记录。查询由后台线程执行，界面显示加载、语法错误和空结果状态；旧请求不会覆盖新请求的结果。

查询示例：

| 页面 | 查询 | 含义 |
| --- | --- | --- |
| 图书 | `Rust` | 文本字段模糊前缀搜索 |
| 图书 | `category:database` | 精确匹配分类 |
| 图书 | `year:[2020 TO 2026]` | 年份范围 |
| 商品 | `price:[100 TO 500]` | 价格范围 |
| 商品 | `stu` | 匹配 `Studio`，也能容忍 `sutdio` 这类前缀拼写偏差 |
| 商品 | `category:accessories AND stock:[10 TO 100]` | 分类及库存组合条件 |
| 日志 | `level:ERROR` | 错误日志 |
| 日志 | `service:search AND duration_ms:[100 TO 600]` | 服务及耗时过滤 |

`TEXT` 字段使用 Tantivy 默认分词器。文本查询优先匹配完整词和准确前缀；三个字符及以上的输入另外允许一次相邻字符颠倒后匹配前缀。因此 `stu` 可以匹配 `Studio` 和 `sutdio`，但不会因删除、插入或替换字符而匹配 `storage`、`Steve`、`su` 等无关词。五个字符及以上的输入还支持对完整词的一次编辑容错，这种容错不会应用到任意长度的前缀上。完整词及准确前缀具有更高权重，颠倒匹配和完整词容错具有较低权重。双引号内的内容保留精确词组语义。演示文本使用英文，不包含中文分词扩展。`STRING` 字段仍精确匹配并区分大小写，数值字段仍支持范围查询。空格分隔的多个词默认使用 AND，也可以显式使用 OR、括号和权重。搜索结果按 Tantivy 查询评分排序。

## SurrealKV

入口为 `/surrealkv`。使用真实的 SurrealKV 本地键值存储，JSON 对象作为值，按不同的键前缀划分三个键空间。

| 子页面 | 地址 | 键前缀 | 演示数量 | 展示字段 |
| --- | --- | --- | --- | --- |
| 用户 | `/surrealkv/users` | `users/` | 36 | key、id、name、email、role |
| 订单 | `/surrealkv/orders` | `orders/` | 30 | key、id、user_id、total、status、created_at |
| 配置 | `/surrealkv/settings` | `settings/` | 24 | key、name、value、scope、description |

默认存储目录是本项目下的 `data/surrealkv`，该目录已加入 Git 忽略规则。也可以通过环境变量 `DATABASE_VIEW_SURREALKV_PATH` 指定另一个目录。演示初始化只补齐缺失的键，不覆盖已有的值；正常退出时关闭存储，后续启动会读回已保存的数据。

数据概览显示各键空间的记录数和存储位置。每个数据页直接扫描对应键空间，每页 15 条，按键升序展示。输入键名或值的一部分进行不区分大小写的包含匹配，例如用户页输入 `Alice` 或 `users/0001`、订单页输入 `paid`、配置页输入 `theme`。SurrealKV 页面的筛选内容按普通文本处理，不使用 Tantivy 查询表达式。

SurrealKV 同样支持 200ms 输入防抖、回车立即筛选、上一页/下一页、空结果提示和失败重试。

## RocksDB

入口为 `/rocksdb`，与 Tantivy、SurrealKV 同级。概览显示三个业务列族的记录数及存储位置，子页面如下：

| 子页面 | 地址 | 列族 | 键前缀 | 演示数量 |
| --- | --- | --- | --- | --- |
| 用户 | `/rocksdb/users` | users | `users/` | 36 |
| 订单 | `/rocksdb/orders` | orders | `orders/` | 30 |
| 配置 | `/rocksdb/settings` | settings | `settings/` | 24 |

使用真实的 RocksDB 存储，默认目录为本项目下的 `data/rocksdb`，也可以通过 `DATABASE_VIEW_ROCKSDB_PATH` 指定目录。字段和演示数据结构与 SurrealKV 一致，两个数据库分别保存数据。启动时以同步写入的批次补齐缺失的演示键，保留已有值及其他列族；正常退出时同步日志并释放数据库句柄。

每个数据页在对应列族和键前缀内扫描，按键升序分页，每页 15 条。支持不区分大小写的键名、值包含筛选，200ms 防抖、回车或按钮立即筛选，以及独立的加载、错误、空结果和重试状态。切换数据库或子页面后保留筛选条件和页码。

## Turso

入口为 `/turso`，与其他数据库同级，使用已固定版本的 `turso` Rust SDK 和本地嵌入式 SQL 存储。概览显示三个表的记录数量和数据库文件位置。

| 子页面 | 地址 | 表 | 键前缀 | 演示数量 |
| --- | --- | --- | --- | --- |
| 用户 | `/turso/users` | users | `users/` | 36 |
| 订单 | `/turso/orders` | orders | `orders/` | 30 |
| 配置 | `/turso/settings` | settings | `settings/` | 24 |

默认文件为本项目下的 `data/turso.db`，可通过 `DATABASE_VIEW_TURSO_PATH` 指定其他文件，父目录会自动创建。每个表使用 `record_key TEXT PRIMARY KEY` 和 `document TEXT NOT NULL` 保存完整键及 JSON 对象，字段与 RocksDB 页面一致。启动时在一个事务中创建表并补齐缺失演示记录，保留已有值；正常退出时执行日志检查点并释放连接和数据库句柄。

Turso 使用原生异步接口在 Tokio 后台执行，同一个连接的查询串行访问。每页 15 条，按键升序展示，支持键名和值的不区分大小写包含筛选、200ms 防抖、回车或按钮立即查询、分页、独立错误与重试状态。输入按普通文本匹配，`%`、`_` 等字符没有 SQL 通配符含义。切换页面保留筛选和页码，列表同样支持查看详情及双击记录行。

当前 nightly 编译器已移除 `core::intrinsics::abort`，Turso 的间接依赖 `branches 0.4.6` 仍在无 `std` 的 nightly 分支引用它；项目显式启用 `branches` 的 `std` 特性，以使用其 `std::process::abort` 实现。

## SQLx / SQLite

入口为 `/sqlx`，与 RocksDB 等数据库同级。通过 SQLx 的 Tokio 异步接口访问内嵌 SQLite，启用 `sqlite-bundled` 将 SQLite 编译进程序，无需额外安装数据库服务。概览显示三个表的记录数和数据库文件位置。

| 子页面 | 地址 | 表 | 键前缀 | 演示数量 |
| --- | --- | --- | --- | --- |
| 用户 | `/sqlx/users` | users | `users/` | 36 |
| 订单 | `/sqlx/orders` | orders | `orders/` | 30 |
| 配置 | `/sqlx/settings` | settings | `settings/` | 24 |

默认文件为本项目下的 `data/sqlx.db`，可通过 `DATABASE_VIEW_SQLX_PATH` 指定其他文件，自动创建父目录。每个表使用 `record_key TEXT PRIMARY KEY` 和 `document TEXT NOT NULL` 保存键及完整 JSON 对象，与 RocksDB 使用相同的字段和演示数据。启动时在一个事务中创建表并补齐缺失记录，保留已有值；使用 WAL 日志模式，正常退出时等待查询完成并关闭连接池。

列表按键升序分页，每页 15 条；支持键名和值的不区分大小写包含筛选、200ms 防抖、立即筛选、加载、空结果、错误及重试状态。筛选按普通文本处理，支持 Unicode，`%`、`_` 和引号均按字面匹配。当前演示实现一次读取对应键空间中的记录，再在后台匹配和分页，适合小规模演示数据。切换页面保留筛选及页码，支持查看详情和双击跳转，详情按完整键参数化读取。

## Fjall

入口为 `/fjall`，与 RocksDB 等数据库同级。使用真实的 Fjall 本地键值存储，三个独立键空间保存 JSON 对象，概览显示各集合记录数和存储目录。

| 子页面 | 地址 | 键空间 | 键前缀 | 演示数量 |
| --- | --- | --- | --- | --- |
| 用户 | `/fjall/users` | users | `users/` | 36 |
| 订单 | `/fjall/orders` | orders | `orders/` | 30 |
| 配置 | `/fjall/settings` | settings | `settings/` | 24 |

默认目录为本项目下的 `data/fjall`，可通过 `DATABASE_VIEW_FJALL_PATH` 指定其他目录。复用其他键值数据库的字段和演示数据，启动时使用原子批次只补齐缺失记录，保留已有值及其他键空间；正常退出时同步日志并释放数据库句柄。

存储打开、快照扫描和详情读取均在 Tokio 阻塞线程池中执行。列表按键升序分页，每页 15 条，支持键名和值的不区分大小写包含筛选、200ms 防抖、立即搜索、加载、空结果、错误及重试状态。切换页面保留筛选和页码，点击“查看详情”或双击记录行可进入独立详情页面，支持特殊字符键及额外 JSON 字段展示。

## 记录详情

六个数据库下的十八个数据列表都提供“操作 / 查看详情”列。点击“查看详情”或双击记录行，都会跳转到该记录的独立详情路由，展示完整字段及其类型；JSON 对象、数组和未在表格中定义的额外字段也会显示。

| 数据库 | 详情路由 | 示例 |
| --- | --- | --- |
| Tantivy | `/tantivy/{books\|products\|logs}/{id}` | `/tantivy/books/1` |
| SurrealKV | `/surrealkv/{users\|orders\|settings}/{key}` | `/surrealkv/users/0001` |
| RocksDB | `/rocksdb/{users\|orders\|settings}/{key}` | `/rocksdb/settings/0001` |
| Turso | `/turso/{users\|orders\|settings}/{key}` | `/turso/users/0001` |
| SQLx / SQLite | `/sqlx/{users\|orders\|settings}/{key}` | `/sqlx/users/0001` |
| Fjall | `/fjall/{users\|orders\|settings}/{key}` | `/fjall/users/0001` |

Tantivy 通过数值 ID 精确读取文档；SurrealKV、RocksDB、Turso、SQLx / SQLite 和 Fjall 通过对应键空间中的完整键读取值，地址只保留键前缀之后的部分。包含中文、空格、斜杠或其他特殊字符的键名使用百分号编码，读取时还原，不会把相似的键当作同一条记录。

详情读取在后台执行，支持加载、读取错误、记录不存在以及重新加载状态。数据库尚未初始化时等待就绪后读取，初始化失败可使用当前数据库的重试入口。点击“返回列表”或通过路由历史返回后，原列表的筛选条件和页码保持不变；详情页的侧边栏仍高亮所属集合。

共享表格字段及查询结果类型位于 `src/records.rs`；Tantivy 索引逻辑位于 `src/catalog.rs`，SurrealKV 存储逻辑位于 `src/kv_catalog.rs`，RocksDB 存储逻辑位于 `src/rocks_catalog.rs`，Turso 存储逻辑位于 `src/turso_catalog.rs`，SQLx / SQLite 存储逻辑位于 `src/sqlx_catalog.rs`，Fjall 存储逻辑位于 `src/fjall_catalog.rs`，路由、列表和记录详情界面位于 `src/ui.rs`，运行时和窗口入口位于 `src/main.rs`。
