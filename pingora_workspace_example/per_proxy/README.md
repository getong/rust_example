# Pingora：通过 CTX 传递每请求状态

根据博文 [Sharing per-request state without locks](https://asaft.dev/blog/pingora-ctx-pattern/)
及其引用的 [Pingora ctx 示例](https://github.com/cloudflare/pingora/blob/main/pingora-proxy/examples/ctx.rs)
实现的可运行项目，使用 Pingora 0.9.1。

## 状态如何传递

`src/proxy.rs` 保留博文中的 `MyProxy`、`MyCtx` 和 `check_beta_user` 设计：

1. **Create**：Pingora 为每个请求调用 `new_ctx()`，创建 `beta_user: false` 的上下文。
2. **Pass**：`request_filter()` 检查请求是否包含 `beta-flag`，把结果写入 `ctx`；
   `upstream_peer()` 读取同一个 `ctx` 选择上游；`response_filter()` 再读取它，添加
   `x-proxy-route: stable` 或 `x-proxy-route: beta` 响应头。
3. **Drop**：请求结束时，上下文由框架释放。即使客户端复用连接，下个请求也有新的上下文。

`MyProxy` 保存共享配置和并发控制器，每请求状态与请求持有的并发许可保存在 `MyCtx` 中，
不需要 `Mutex<HashMap<...>>` 或全局请求 ID。许可在请求完成时释放，即使请求提前退出，
上下文被释放时也会自动归还许可。`request_filter()` 返回 `Ok(false)` 表示继续转发；若返回
`Ok(true)`，则该回调必须已经自行完成客户端响应。

与博文一致，**仅判断请求头是否存在**，所以 `beta-flag: 0` 也会进入 beta 上游。

## Tokio 异步并发

Pingora 自己创建 Tokio runtime、接受连接并调度异步任务，`ProxyHttp` 中的过滤器本来就是
`async fn`。代理的 `main()` 负责初始化，随后由 `server.run_forever()` 接管运行时。
同一个请求的回调按阶段执行，不同请求之间可以并发运行。

不指定 YAML 或 `--threads` 时，工作线程数默认采用系统可用 CPU 数；`pingora.yaml`
显式设置两个工作线程、每监听 fd 两个 accept 任务，并启用 `work_stealing`。

`request_filter()` 使用 `tokio::sync::Semaphore` 异步获取许可，最多同时转发
`--max-inflight-requests` 个请求（默认 1024，所有 worker 共享）。等待许可超过
`--request-queue-timeout-ms`（默认 1000 毫秒）时，返回 HTTP 503 和 `Retry-After: 1`，
并关闭该客户端连接。这是活跃请求数量限制，空闲客户端连接与排队中的请求不占许可，
因此它不等同于 TCP 连接总数限制。

演示上游使用 `#[tokio::main]`、`tokio::net::TcpListener` 和 `tokio::try_join!` 同时运行
stable、beta 两个 HTTP 服务。其 `--delay-ms` 参数通过 `tokio::time::sleep().await`
模拟 I/O 等待，等待期间工作线程可以处理其他请求：

```bash
cargo run -p per_proxy --bin mock_upstreams -- --delay-ms 200
```

## 本地运行

需要 Rust 工具链、C/C++ 构建工具和 CMake。项目启用 Pingora 的 rustls TLS
后端，底层使用 AWS-LC；首次构建需要编译其本地依赖。

在当前目录打开两个终端，第一个启动两个模拟上游：

```bash
cargo run -p per_proxy --bin mock_upstreams
```

第二个启动代理：

```bash
cargo run -p per_proxy
```

默认代理监听 `127.0.0.1:6190`，普通请求转发到 `127.0.0.1:8081`，beta 请求转发到
`127.0.0.1:8082`。模拟上游在 JSON 中返回自身的路由名称和请求路径。

```bash
curl -i http://127.0.0.1:6190/hello
curl -i http://127.0.0.1:6190/hello -H 'beta-flag: 1'
curl -i http://127.0.0.1:6190/hello -H 'beta-flag: 0'
```

第一条返回 `x-proxy-route: stable` 和 `{"upstream": "stable", "path": "/hello"}`；
后两条返回 `x-proxy-route: beta` 和对应的 beta JSON。

代理和模拟上游均可通过 Ctrl+C 停止。全部命令行选项可通过
`cargo run -p per_proxy -- --help` 查看。

## 连接池、线程与超时配置

通过 `--conf` 加载 Pingora 原生 YAML 配置，仓库中的 `pingora.yaml` 提供示例：

```bash
cargo run -p per_proxy -- --conf pingora.yaml
```

其中 `threads` 是每个服务的工作线程数；`listener_tasks_per_fd` 是每个监听 fd 上的
accept 任务数；`upstream_keepalive_pool_size` 是按 worker 配置的上游空闲连接池容量。
Pingora 0.9.1 会将池容量乘以工作线程数，形成实际的共享空闲池容量，示例配置为
`128 × 2 = 256`。它控制的是可复用的空闲上游连接，并不限制正在使用的连接或客户端
TCP 连接总数。这个示例没有实现总连接数硬上限。

`max_retries` 控制上游重试次数，另外两个 shutdown 字段控制优雅停机的等待时间。
命令行的 `--threads`、`--listener-tasks-per-fd` 和 `--upstream-keepalive-pool-size`
可以覆盖 YAML 中的对应值：

```bash
cargo run -p per_proxy -- \
  --conf pingora.yaml \
  --threads 4 \
  --listener-tasks-per-fd 2 \
  --max-inflight-requests 1024 \
  --request-queue-timeout-ms 1000 \
  --upstream-keepalive-pool-size 256 \
  --connect-timeout-secs 3 \
  --total-connect-timeout-secs 8 \
  --upstream-read-timeout-secs 30 \
  --upstream-write-timeout-secs 15 \
  --upstream-idle-timeout-secs 60 \
  --downstream-read-timeout-secs 15 \
  --downstream-write-timeout-secs 15 \
  --downstream-keepalive-secs 30
```

| 命令行参数 | 默认值 | 控制范围 |
| --- | --- | --- |
| `--threads` | 可用 CPU 数或 YAML | 每个服务的工作线程数 |
| `--listener-tasks-per-fd` | 2 或 YAML | 每个监听 fd 的 accept 任务数 |
| `--upstream-keepalive-pool-size` | Pingora 默认值或 YAML | 每 worker 的上游空闲池容量 |
| `--connect-timeout-secs` | 5 | 上游 TCP 建连 |
| `--total-connect-timeout-secs` | 10 | 整体上游连接建立，包含 TLS 握手 |
| `--upstream-read-timeout-secs` | 10 | 读取上游响应 |
| `--upstream-write-timeout-secs` | 10 | 向上游写入请求 |
| `--upstream-idle-timeout-secs` | 60 | 上游连接在空闲池中等待复用 |
| `--downstream-read-timeout-secs` | 10 | 读取客户端请求体 |
| `--downstream-write-timeout-secs` | 10 | 向客户端写入响应 |
| `--downstream-keepalive-secs` | 60 | HTTP/1 客户端连接等待下个请求；0 关闭复用 |

`--*-secs` 超时单位为秒，排队超时 `--request-queue-timeout-ms` 单位为毫秒；
除了客户端 keepalive 可以设为 0，其余超时必须大于 0。
读写超时是相应阶段的 I/O 超时，不是整个请求的总时限。
本示例沿用 Pingora 默认错误处理，上游读取超时会返回 HTTP 502。
客户端请求头在进入 `request_filter()` 前已由框架读取，因此这里设置的客户端读取超时
用于后续请求体读取，不会改变首个请求头的框架读取超时。

## 使用博文中的 HTTPS 上游

本地演示默认使用 HTTP。可以通过参数改为博文中的两个 HTTPS 地址，
同时将 TLS SNI 和上游 `Host` 设置为 `one.one.one.one`：

```bash
cargo run -p per_proxy -- \
  --stable-upstream 1.1.1.1:443 \
  --beta-upstream 1.0.0.1:443 \
  --upstream-tls \
  --upstream-host one.one.one.one
```

此模式不需要启动模拟上游，但需要能够访问这些公网地址。

## rustls 与后量子密钥交换

`pingora-core` 和 `pingora-proxy` 均启用 `rustls`，关闭默认特性并移除 `openssl`。
程序在创建 Pingora 服务前显式安装 `rustls::crypto::aws_lc_rs::default_provider()`，
避免 Pingora 自带的初始化函数先安装 `ring` provider。

使用的 rustls 0.23.49 默认优先提供 `X25519MLKEM768`，将传统 X25519 与后量子
ML-KEM-768 密钥交换组合使用。该版本的 `prefer-post-quantum` 特性已经不再起作用，
所以直接选择 AWS-LC provider 即可，无需添加此特性。

该能力作用于启用 `--upstream-tls` 后的 TLS 1.3 上游连接；对端也需要支持该混合组，
才能协商使用。对端不支持时仍可回退到传统密钥交换，默认的本地 HTTP 演示不涉及 TLS。
这是密钥交换的安全增强，不代表请求延迟一定降低。

验证时可以查看实际依赖特性：

```bash
cargo tree -p per_proxy -e features -i rustls
```

## 构建检查

```bash
cargo fmt -p per_proxy -- --check
cargo clippy -p per_proxy --all-targets -- -D warnings
```

```bash
cargo run -p per_proxy --bin mock_upstreams -- --delay-ms 200
cargo run -p per_proxy -- --threads 4 --max-inflight-requests 1024
```
