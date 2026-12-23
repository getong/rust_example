# Rust tracing + Vector

可运行的日志采集示例：Rust 使用 `tracing` 生成结构化 JSON 日志，Docker 中的 Vector 读取日志文件、解析字段并转发到控制台和归档文件。

```text
Rust tracing → logs/app.YYYY-MM-DD.json → Vector file source
                                           ↓ remap / VRL
                              Docker 日志 + output/events-YYYY-MM-DD.json
```

## 一键运行

需要 Rust（支持 edition 2024）、Docker 和 Docker Compose。macOS / Windows 请先启动 Docker Desktop；Windows 可通过 WSL 或支持 Bash 的环境执行脚本。

```bash
./run.sh
```

脚本创建日志目录，校验 Vector 配置、运行 VRL 测试、等待 Vector 健康，再运行 Rust 示例。示例模拟 5 个请求，包含 DEBUG、INFO、WARN 和一次模拟 ERROR，随后正常退出；Vector 持续运行。

也可以分步执行：

```bash
./scripts/vector.sh up
cargo run
./scripts/vector.sh logs
```

`logs` 持续跟踪 Docker 日志，按 Ctrl+C 退出查看。查看归档数据：

```bash
cat output/events-*.json
```

每行一个 JSON 对象。请求事件保留 `timestamp`、`level`、`message`、`target`、`span.request_id` 和 `spans`；Vector 添加 `service`、`environment`、`collector`，并保留文件来源元数据。

## Rust 接入方式

核心代码在 `src/main.rs` 的 `init_tracing`：

- `tracing-subscriber` 的 `.json().flatten_event(true)` 将事件字段写到 JSON 顶层。
- `.with_current_span(true).with_span_list(true)` 保留当前 span 和父级上下文。
- `tracing-appender` 每天按 UTC 轮转文件；非阻塞写入器使用 `lossy(false)`，队列满时产生背压。
- `WorkerGuard` 保留到 `main` 结束，正常退出时刷新队列；文件和标准输出共用同一 JSON 格式。
- `#[instrument]` 自动记录请求参数，`info!`、`warn!`、`error!` 增加业务字段。

环境变量：

| 变量 | 默认值 | 作用 |
| --- | --- | --- |
| `RUST_LOG` | `info,vector_tracing=debug` | tracing 日志过滤 |
| `LOG_DIR` | `logs` | Rust 日志目录 |

```bash
RUST_LOG=info cargo run
```

Compose 默认挂载项目的 `./logs`；修改 `LOG_DIR` 后也需要修改对应的挂载路径。`service` 和 `environment` 在 `vector/vector.yaml` 中设置，接入实际服务时一起修改。

## Vector 管理与验证

```bash
./scripts/vector.sh status
./scripts/vector.sh validate
./scripts/vector.sh test
./scripts/vector.sh down
cargo test
```

使用固定镜像 `timberio/vector:0.64.0-alpine`。配置在 `vector/vector.yaml`，部署在 `compose.yaml`。API 通过宿主机的 `127.0.0.1:8686` 提供健康检查：

```bash
curl --fail http://127.0.0.1:8686/health
```

`vector-data` Docker volume 保存读取位置，普通 `down` 不删除它；首次发现文件从开头读取，重启后按照 checkpoint 继续。归档日志保存在宿主机 `output/`。不要把 `down --volumes` 当成普通重启，否则会丢失 checkpoint，可能重新采集历史日志。

文件 source 先读取每行文本，remap 再解析 tracing JSON、转换时间戳并添加服务字段。无效 JSON 或时间戳会丢弃，并由 Vector 自身记录处理错误；配置内包含字段解析和无效 JSON 的测试。

`malformed_json_is_dropped` 测试故意输入无效 JSON，因此测试期间出现转换失败的 ERROR 日志属于预期；以测试结果 `passed` 为准。

这里采集的是带 span 上下文的**日志**。若需要跨服务分布式 trace 和瀑布图，还需要 `tracing-opentelemetry`、OTLP 以及支持 trace 的后端。需要集中检索时，可将当前归档 sink 替换或扩展为 Loki、Elasticsearch 等后端。

这个本地示例保留轮转文件，需要自行配置旧文件清理；正常退出刷新和 checkpoint 不代表端到端 exactly-once 或异常断电零丢失。
