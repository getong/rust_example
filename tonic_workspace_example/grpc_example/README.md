# 使用 grpc crate 的 Rust gRPC Todo 示例

客户端和服务端均使用 `grpc = "=0.8.3"`，通过 `grpc-protobuf` 和 `protobuf` 编解码消息。

版本选择：`grpc 0.8.3` 是 `stepancheg/grpc-rust` 的实现，提供 `ServerBuilder`、`ClientStubExt` 等完整的两端 API。`grpc 0.9.0` 是另一套实现，其公开 API 尚不包含服务端模块，因此本示例固定使用 `0.8.3`。本包不使用 Tonic 或 Prost。

## 功能

- `CreateTodo`：创建待办事项；名称去除首尾空白后不能为空，优先级范围为 1～5。
- `GetTodos`：查询当前服务端保存的全部待办事项。
- 参数无效时返回 `status = false` 和 `error` 错误说明，客户端以非零退出码结束。
- 数据保存在内存中，服务端重启后清空。

## 文件结构

```text
grpc_example/
├── Cargo.toml
├── build.rs          # 编译协议，生成消息、客户端和服务端接口
├── proto/todo.proto  # RPC 和消息定义
└── src/
    ├── lib.rs        # 引入生成代码，实现 Todo trait
    ├── main.rs       # 客户端：查询 → 创建 → 再查询
    └── server.rs     # 使用 grpc::ServerBuilder 注册服务
```

`build.rs` 调用 `protoc` 读取协议描述，再使用 `protobuf-codegen` 生成消息代码，使用 `grpc-compiler` 生成 RPC 接口，输出到 Cargo 的 `OUT_DIR`，无需另外安装代码生成插件。`grpc` 内部管理其网络运行时；本包使用 Tokio 等待 RPC 结果、设置客户端超时和接收 Ctrl+C。

## 运行

需要支持 Rust 2024 edition 的 Rust 工具链，以及 PATH 中的 `protoc`。macOS 可以使用 `brew install protobuf` 安装，Ubuntu/Debian 可以使用 `sudo apt install protobuf-compiler` 安装。在当前目录启动服务端：

```bash
cargo run -p grpc_example --bin grpc-example-server
```

另开一个终端，在当前目录运行客户端：

```bash
cargo run -p grpc_example --bin grpc-example-client
```

也可以传入名称、描述和优先级：

```bash
cargo run -p grpc_example --bin grpc-example-client -- "学习 gRPC" "编写 Rust 客户端" 2
```

在刚启动的服务端上运行默认客户端，输出：

```text
创建前 Todo 数量: 0
创建成功: true
创建后 Todo 数量: 1
- 学习 Rust gRPC | 使用 grpc crate 创建并查询 Todo | 优先级: 1 | 已完成: false
```

验证参数校验：

```bash
cargo run -p grpc_example --bin grpc-example-client -- "" "名称不能为空" 1
cargo run -p grpc_example --bin grpc-example-client -- "无效优先级" "范围为 1 到 5" 6
```

无效数据不会被保存。这里使用响应中的 `status` / `error` 表示业务校验失败，因为 `grpc 0.8.3` 的 `send_grpc_error` 在尚未发送响应头时会返回 HTTP 500，其客户端会将详细状态遮蔽为 `Other("not 200")`。

## 自定义监听地址

默认服务端监听 `127.0.0.1:50051`，客户端连接 `http://127.0.0.1:50051`。如果与其他示例冲突，分别在两个终端执行：

```bash
GRPC_ADDR=127.0.0.1:50052 cargo run -p grpc_example --bin grpc-example-server
GRPC_ENDPOINT=http://127.0.0.1:50052 cargo run -p grpc_example --bin grpc-example-client
```

`GRPC_ADDR` 和 `GRPC_ENDPOINT` 使用 IP 地址及端口；客户端地址可带 `http://` 前缀。本示例使用明文 HTTP/2，不配置 TLS。每个客户端 RPC 最多等待 5 秒。服务端收到 Ctrl+C 后释放 `grpc::Server` 并退出。

## 核心 API

- 服务端：`grpc::ServerBuilder::new_plain()` 注册生成的 `TodoServer::new_service_def(...)`。
- 处理请求：实现生成的 `Todo` trait，通过 `ServerRequestSingle` 读取消息，使用 `ServerResponseUnarySink::finish` 返回结果。
- 业务错误：`CreateTodoResponse` 的 `status` / `error` 字段携带校验结果；服务端内部错误使用 `ServerResponseUnarySink::send_grpc_error`。
- 客户端：通过 `ClientStubExt::new_plain` 建立客户端，传入 `RequestOptions` 调用生成的方法，通过 `SingleResponse::drop_metadata()` 获取响应消息。
