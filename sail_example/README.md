# Sail Rust 客户端示例

Rust 客户端通过 **Spark Connect gRPC** 将读文件、SQL 聚合和写 Parquet 的计划发送给 Sail。
数据计算发生在 Sail 服务端；客户端只构建请求、解码 Arrow IPC 结果并显示表格。
客户端使用 `tonic`、`prost` 和 Arrow，不需要 JVM、PySpark 或链接 Sail 的服务端 crate。
项目内附与本地 Sail 对应的协议文件，来源见 [proto/README.md](proto/README.md)。

## 环境

- 支持 Rust 2024 edition 的 Rust/Cargo。
- `protoc`，macOS 可使用 `brew install protobuf`。
- Bash、`nc`、Python 3 和已有 Sail 二进制，默认 `/Users/gerald/test/rust/target/release/sail`。
- 该 Sail 二进制内嵌 Python 3.14，服务启动仍需要其 Python 运行时。macOS 脚本会检查
  `otool -L` 中的链接路径，路径缺少标准库时使用 `python3.14` 的 `sys.base_prefix` 设置
  `PYTHONHOME`。可通过 `SAIL_PYTHON_BIN` 或 `PYTHONHOME` 显式指定。

## 一键运行

```bash
./build.sh
./scripts/start-sail.sh
./run.sh
./scripts/run-examples.sh all
```

服务和客户端分别启动。`run.sh` 在客户端尚未构建时自动构建，然后连接已经启动的 Sail，读取
`data/orders.csv`，过滤已支付订单，按地区统计订单数、数量和收入，写入新的
`data/output/run-时间戳-PID/` 目录，再通过 Sail 回读 Parquet。金额使用 DECIMAL。
示例数据应得到以下结果，总收入为 `5981.00`：

| region | order_count | units | revenue |
| --- | ---: | ---: | ---: |
| South | 2 | 3 | 2797.00 |
| West | 3 | 6 | 2074.00 |
| East | 2 | 5 | 665.00 |
| North | 1 | 5 | 445.00 |

客户端脚本均不启动或停止 Sail；未启动服务时会提示先运行 `start-sail.sh`。

## 独立后台服务

```bash
./scripts/start-sail.sh
./scripts/status-sail.sh
tail -f .sail/server.log
./scripts/stop-sail.sh
```

启动器使用 Python 标准库执行双重 fork 和 `setsid`，创建独立会话，脱离控制终端。
Sail 进程由系统接管，父进程为 PID 1，标准输入连接 `/dev/null`，输出追加到
`.sail/server.log`；启动脚本退出、关闭终端、客户端退出后，服务继续运行。
`status-sail.sh` 显示 PID、PPID、进程组、终端及运行时长，便于检查独立运行状态。
`stop-sail.sh` 负责显式停止，重复启动会复用原服务。

Python 仅用于一次性启动器和 Sail 自身的内嵌运行时；数据调用和全部示例仍是 Rust。
这是当前用户的独立后台进程，不注册开机自启或自动重启服务。

## 扩展示例

```bash
./scripts/run-examples.sh list
./scripts/run-examples.sh all
./scripts/run-examples.sh joins
./scripts/run-examples.sh windows
./scripts/run-examples.sh arrow
./scripts/run-examples.sh etl
```

`list` 不需要 Sail 已启动，其余示例需要先启动服务。每组示例也能独立运行，所需临时视图会
在本次客户端会话中注册；不依赖前一组示例的运行结果。

| 名称 | Rust 源码 | 内容 |
| --- | --- | --- |
| `basics` | `src/examples/basics.rs` | range、筛选、表达式、字符串清洗、CASE、NULL |
| `joins` | `src/examples/joins.rs` | CSV 事实表关联商品维表；INNER、LEFT、ANTI JOIN；收入和毛利 |
| `windows` | `src/examples/windows.rs` | ROW_NUMBER、每地区 Top 2、累计窗口 |
| `timeseries` | `src/examples/timeseries.rs` | CSV + JSON 关联、日期统计、三行移动平均、上次购买时间 |
| `json` | `src/examples/json.rs` | 嵌套 STRUCT 字段访问、EXPLODE 数组、商品数量汇总 |
| `quality` | `src/examples/quality.rs` | 全字符串脏数据、TRY_CAST、空值、异常分类、有效订单汇总 |
| `arrow` | `src/examples/arrow.rs` | Rust 构造两个 RecordBatch、上传给 Sail、返回数组强类型读取 |
| `etl` | `src/examples/etl.rs` | 订单 + 商品 + 时间三表关联，日期分区 Parquet，回读核对数量和收入 |
| `concurrent` | `src/examples/concurrent.rs` | tokio::join! 并发百万行聚合，同名临时视图的会话隔离 |

示例数据包含 `orders.csv`、`products.csv`、`order_events.jsonl`、`events.jsonl` 和
`dirty_orders.csv`。原始 `demo` 命令保持可用。典型结果：

- JOIN：Displays 收入 `3897.00`、毛利 `1197.00`；Accessories 收入 `2084.00`、毛利 `964.00`。
- 未售商品为 Webcam；脏数据 9 行中有 3 行有效，总收入 `3441.00`。
- 三天收入为 `1964.00`、`377.00`、`3640.00`；示例日期是数据中的固定值。
- Arrow 示例平均温度：sensor-a 为 `22.0`、sensor-b 为 `31.0`、sensor-c 为 `26.0`。
- ETL 核对数量 `19`、收入 `5981.00`；输出含 `order_date=2026-12-20/` 等分区目录。

窗口示例的移动平均按最近三条日期记录计算；当前样例日期连续，有日期缺口时不是自然日窗口。
ETL 内置数量和收入核对；并发示例内置会话隔离核对，失败会返回非零退出码。

脚本默认把 ETL 输出写入新的 `data/output/examples-时间戳-PID/daily_sales/`，可以指定：

```bash
./scripts/run-client.sh examples etl --output-dir ./data/output/report
./scripts/run-client.sh examples etl --output-dir ./data/output/report --overwrite
./scripts/run-examples.sh all --data-dir /absolute/path/example-data
```

替换数据时需保持相应 schema；ETL 核对假设每条已支付订单都能关联到唯一的商品和时间记录。

## 单独启停和执行 SQL

```bash
./scripts/start-sail.sh
./scripts/status-sail.sh
./scripts/run-sql.sh 'SELECT id, id * 2 AS doubled FROM range(10) ORDER BY id'
./scripts/run-sql.sh 'SELECT COUNT(*) AS rows FROM range(1000000)'
./scripts/run-sql.sh --file ./data/example.sql
./scripts/stop-sail.sh
```

`sql` 每次接收一条 SQL 语句；SQL 文件也应只含一条语句。每次启动客户端创建独立会话，
同一次运行的所有请求共享该会话，结束时主动释放。临时视图不会跨客户端进程保留。
查询持久化结果时，可在 SQL 中使用绝对路径：

```bash
./scripts/run-sql.sh 'SELECT * FROM parquet.`/absolute/path/to/output` ORDER BY revenue DESC'
```

客户端将查询结果收集到内存后显示，查询大表时请使用聚合或 `LIMIT`。示例不实现断线重连、
流处理、认证或完整 Spark DataFrame API；单条 gRPC 响应上限为 64 MiB。

## 自定义输入、输出和服务地址

```bash
SAIL_PORT=50052 ./scripts/start-sail.sh
SAIL_PORT=50052 ./run.sh
SAIL_PORT=50052 ./scripts/stop-sail.sh

SAIL_INPUT=/absolute/path/orders.csv SAIL_OUTPUT=/absolute/path/summary ./run.sh

./scripts/run-client.sh demo \
  --input ./data/orders.csv --output ./data/output/summary
./scripts/run-client.sh demo \
  --input ./data/orders.csv --output ./data/output/summary --overwrite

SAIL_ENDPOINT=http://remote-host:50051 ./scripts/run-sql.sh 'SELECT 1 AS value'
./scripts/run-client.sh --endpoint sc://127.0.0.1:50051 \
  --timeout-secs 300 sql 'SELECT COUNT(*) FROM range(10000000)'
```

输入 CSV 列必须与 `data/orders.csv` 一致，首行是表头，类型在 `src/main.rs` 中显式定义。
输出默认遇到已存在路径时报错，只有 `--overwrite` 才覆盖该目录。Parquet 输出为目录，
其中包含一个或多个数据文件。文件读写路径由 Sail 服务端解释；远程部署需要使用服务器
可见的路径或双方共享的存储。`demo` 还会在客户端检查本地输入文件是否存在。

| 环境变量 | 默认值 / 用途 |
| --- | --- |
| `SAIL_BIN` | `/Users/gerald/test/rust/target/release/sail`，必须是绝对路径 |
| `SAIL_IP` / `SAIL_PORT` | `127.0.0.1` / `50051`，启停服务时保持相同配置 |
| `SAIL_ENDPOINT` | 根据 IP/端口生成的 HTTP 地址，只影响客户端连接 |
| `SAIL_PYTHON_BIN` | 用于推导 `PYTHONHOME` 的 Python 可执行文件 |
| `PYTHONHOME` | 显式指定 Sail 内嵌 Python 的运行时目录 |
| `SAIL_STATE_DIR` | 项目 `.sail/`，存放 PID、启动锁和日志 |
| `SAIL_CLIENT_BIN` | `${CARGO_TARGET_DIR:-项目/target}/debug/sail_example` |
| `SAIL_INPUT` / `SAIL_OUTPUT` | 一键示例的输入文件 / 输出目录 |

脚本检测 TCP 端口就绪后返回，首次 SQL RPC 会验证服务是否能处理请求。
启动时若端口由其他进程占用会报错；停止时只向 PID 文件中且命令与配置匹配的进程发出 SIGTERM。
连接已有或远程服务时直接运行 `run-client.sh` / `run-sql.sh`；所有客户端脚本都只连接服务。
修改 Rust 代码后重新执行 `./build.sh`；脚本仅在客户端不存在时自动构建。

## 在自己的 Rust 代码中调用

`src/client.rs` 提供可复用的 `SailClient`，包括 `connect`、`register_file_view`、`sql`、
`register_arrow_view`、`write_parquet`、`write_parquet_partitioned` 和 `close`。
`sql` 返回 `Vec<arrow_array::RecordBatch>`，可以继续使用 Arrow API。

```rust
use std::time::Duration;
use sail_example::SailClient;

async fn query_sail() -> anyhow::Result<()> {
    let mut client = SailClient::connect(
        "http://127.0.0.1:50051", Duration::from_secs(120),
    ).await?;
    let result = client.sql("SELECT COUNT(*) FROM range(1000000)").await;
    let cleanup = client.close().await;
    let batches = result?;
    cleanup?;
    println!("{} batches", batches.len());
    Ok(())
}
```

SQL 通过 `Command.SqlCommand` 执行，服务返回 relation 时再用 `Plan.Root` 获取数据；
CSV 和 Parquet 使用 `Read.DataSource`，写文件使用 `WriteOperation`。
这样 DDL、查询与文件操作都由 Sail 处理。请求使用不重连的执行模式；请求或解码失败会返回错误，
命令行会尝试释放会话并以非零退出码退出。
