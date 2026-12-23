# Rust 嵌入 VRL + Vector 日志处理

参考 `../vector_tracing/scripts/vector.sh` 的启动方式，处理该项目已经采集、解析并归档的 Vector JSON 日志。提供两种执行方式，共用 `vrl/normalize.vrl`：Rust 适合离线调试与重放，Vector 适合持续采集与转发。

```text
vector_tracing 的 Rust tracing
  → logs/app.*.json
  → 原 Vector：parse_json、补充 service / environment / collector
  → vector_tracing/output/events-*.json
      ├─ 当前 Rust 程序：编译并执行 normalize.vrl → stdout JSONL
      └─ 当前 Vector：file → decode_event → normalize.vrl
                                         ├─ console
                                         ├─ output/normalized-*.json
                                         └─ 出错：output/rejected-*.json
```

VRL（Vector Remap Language）是处理单个事件的转换语言。Vector 负责读取文件、保存 checkpoint、缓冲和输出；`remap` transform 负责执行 VRL。也可以像本例一样，通过 `vrl` crate 将编译器和运行时嵌入 Rust 程序。

## 1. 先运行 Rust 示例，无需 Docker

在当前项目目录执行，需要支持 edition 2024 的 Rust 工具链：

```bash
./run.sh
# 或
cargo run -p vrl_example
```

默认处理 `examples/vector-events.jsonl` 的 4 条事件。stdout 只输出每行一个 JSON 对象，处理数量输出到 stderr，可以直接保存结果：

```bash
./run.sh > /tmp/normalized.jsonl
```

转换后的请求事件包含：

```json
{
  "level": "info",
  "message": "request completed",
  "status_code": 500,
  "status_class": "server_error",
  "request_id": 4,
  "http_method": "GET",
  "http_path": "/demo",
  "service": "vector_tracing",
  "environment": "local",
  "collector": "vector",
  "processed_by": "vrl",
  "is_error": true
}
```

这里只展示部分字段。原有 `timestamp`、`span`、`spans`、`file` 等字段会保留。`level` 转为小写；字符串 HTTP 状态码转为整数并划分五类；`ERROR` 日志或 HTTP 5xx 标记为错误；从 span 提取请求信息。没有状态码的启动日志、调试日志也能处理。

## 2. 处理参考项目的真实 Vector 数据

如果已有 `../vector_tracing/output/events-*.json`，直接执行：

```bash
./run.sh ../vector_tracing/output/events-*.json > /tmp/vector-normalized.jsonl
```

多个文件共用一次 VRL 编译。也支持 stdin：

```bash
cat ../vector_tracing/output/events-*.json | ./run.sh -
```

尚未生成数据时，先启动 Docker Desktop，再运行参考项目已有脚本：

```bash
(cd ../vector_tracing && ./run.sh)
./run.sh ../vector_tracing/output/events-*.json
```

上游采集是异步的；生产者退出后，若归档文件还未出现，稍等并查看参考项目的 `./scripts/vector.sh logs`。Rust 程序读取文件当前已有内容，到 EOF 就退出，不持续跟踪。避免把输出重定向到输入文件。

输入必须是**已解析的 Vector 日志事件 JSONL**，即每行一个对象；不接受 JSON 数组，也不会再次解析 `.message` 中嵌套的 JSON。空行跳过。JSON、字段类型、时间戳或 VRL 执行错误会显示文件名与行号并以非零状态退出；出错前已输出的事件可能已经写入，因此命令失败时应丢弃或检查部分结果。

## 3. 在 Vector 中持续执行同一份 VRL

Docker Compose 使用 `timberio/vector:0.64.0-alpine`。下面的启动脚本会检查配置、运行 Vector 内置测试，再等待健康检查通过：

```bash
./scripts/vector.sh up
./scripts/vector.sh logs
```

当前 Vector 只读挂载 `../vector_tracing/output`，读取上游归档文件并继续处理。首次发现文件从头读取；后续按独立的 `vector-data` volume 保存的 checkpoint 继续。当前 Vector 使用宿主机端口 **8687**，可以和参考项目的 **8686** 同时运行。

```bash
curl --fail http://127.0.0.1:8687/health
cat output/normalized-*.json
./scripts/vector.sh status
./scripts/vector.sh validate
./scripts/vector.sh test
./scripts/vector.sh down
```

`logs` 持续跟踪，Ctrl+C 退出查看。`down` 保留 checkpoint；删除 volume 会改变重放行为。本例保留日志文件，需要自行清理历史归档，也不保证端到端 exactly-once。

`vector/vector.yaml` 中的两个 transform 分别完成：

```yaml
transforms:
  decode_event:
    type: remap
    inputs: [vector_events]
    source: |
      . = object!(parse_json!(.message))
  normalize:
    type: remap
    inputs: [decode_event]
    file: /etc/vector/vrl/normalize.vrl
```

这是核心配置节选；完整配置还设置了 `drop_on_error`、`drop_on_abort` 和 `reroute_dropped`。文件 source 默认把一行文本放在 `.message`；第一步还原归档事件对象，第二步执行共享脚本。错误事件送到 `rejected` sink，成功事件送到正常归档。修改 VRL 后重新执行 `./scripts/vector.sh up`，让校验、测试和重启使用新脚本。

这里为了展示接入已有 Vector 数据而使用两级 Vector。实际部署时，可以把 `normalize` 放进原项目的配置，令 `inputs: [parse_tracing]`，挂载脚本并将原 sinks 的输入改为 `normalize`，即可在一次采集中完成处理。应同时配置错误路由以保留失败事件。

## 4. Rust 如何嵌入 VRL

`src/lib.rs` 中的 `VrlProcessor` 展示核心步骤：

1. `vrl::stdlib::all()` 获取当前编译功能提供的函数，再调用 `vrl::compiler::compile`；编译一次，多条事件复用 `Program`。
2. 把 `serde_json::Value` 转成 VRL `Value`，放进 `TargetValue.value`；`.` 指向事件，`%` 指向 metadata。
3. 每条事件执行前调用 `Runtime::clear()`，清空局部变量状态，再通过 `Runtime::resolve` 执行。
4. 输出执行后修改的 `target.value`。`resolve` 的返回值是最后一个表达式的值，不能当作完整事件使用。

`src/main.rs` 负责文件 / stdin 读取、逐行 JSON 解析、错误上下文和结果输出。Rust 示例默认通过 `include_str!` 嵌入 VRL，因此修改默认脚本后需要重新构建；`cargo run` 会自动完成。要在运行时加载脚本：

```bash
./run.sh --program vrl/normalize.vrl examples/vector-events.jsonl
```

自定义脚本只适用于 Rust 已注册的函数；Vector 专用函数、secret 和 metadata 的上下文需要宿主另行提供。这里启用 `vrl` 0.41.0 的 `stdlib-base`，不启用默认 CLI、网络等可选函数。Cargo crate 与 Vector 镜像使用各自的版本号，不代表内部 VRL 版本完全一致，因此两边都提供验证。

VRL 的常用语法：

| 写法 | 含义 |
| --- | --- |
| `.level = downcase(string!(.level))` | 字段类型检查并转换日志级别 |
| `to_int!(.status_code)` | 转成整数；失败则终止当前事件的执行 |
| `string(.service) ?? "vector_tracing"` | 类型检查失败时使用默认服务名 |
| `exists(.span.request_id)` | 检查字段是否存在 |
| `.span."http.method"` | 访问名称中包含点号的键 |
| `assert!(condition, "reason")` | 校验业务约束 |

函数名后面的 `!` 表示失败时终止当前事件；错误由宿主处理。Rust 示例返回错误并停止批次，Vector 根据 remap 的错误配置路由事件。`??` 表示错误回退。VRL 会在编译阶段检查类型和未处理的可失败表达式，因此修改脚本后应先编译和测试。

## 验证

```bash
cargo test -p vrl_example
./scripts/vector.sh validate
./scripts/vector.sh test
```

Rust 测试覆盖字段转换、span 保留、错误后继续使用处理器、返回完整事件、编译诊断和 CLI 行号。Vector 测试覆盖文件解码到转换的完整链路，以及非法 JSON 和时间戳的错误路由；测试刻意触发错误日志，以最终测试结果为准。
