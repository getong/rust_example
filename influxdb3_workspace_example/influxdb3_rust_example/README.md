# InfluxDB 3 Rust 示例

参考 `/Users/gerald/test/rust/influxdb3-rust/examples/quickstart.rs`，使用当前项目已声明的 `influxdb3-client = "0.3.0"`。

示例依次执行：

1. 使用 `Point` 构建两条天气数据，演示 tag 和浮点数、整数、布尔字段，并批量写入 `rust_weather` 表。
2. 使用原始 line protocol 向 `rust_cpu` 表写入一条 CPU 数据。
3. 使用 SQL 查询最近的天气数据。
4. 使用 `.param()` 绑定城市和主机参数，执行筛选及计数查询。
5. 使用 InfluxQL 按城市计算平均温度。

写入时不指定时间戳，由服务端生成时间；重复运行会追加数据，查询和聚合会包含之前写入的记录。查询结果按列名和行值输出。

## 运行

先启动 InfluxDB 3，准备好可写入、可查询的数据库和对应 token。下面以本地服务 `http://localhost:8181`、数据库 `weather` 为例：

```bash
export INFLUX_HOST='http://localhost:8181'
export INFLUX_DATABASE='weather'
export INFLUX_TOKEN='替换为你的实际 token'
export INFLUX_WRITE_USE_V2_API='false'

cargo run -p influxdb3_rust_example
```

`Client::from_env()` 读取上述配置。`INFLUX_HOST` 和 `INFLUX_DATABASE` 必填；启用认证时还需要 `INFLUX_TOKEN`。示例中不保存实际 token。

`INFLUX_WRITE_USE_V2_API=false` 选择 InfluxDB 3 的 `/api/v3/write_lp` 写入接口。连接需要 V2 兼容写入接口的部署时，将其设为 `true`。SQL 和 InfluxQL 查询通过 Arrow Flight/gRPC 执行，因此配置的地址需要支持该协议。

程序成功写入后会输出 `Wrote ...`，随后输出查询的列名、数据行和聚合结果。程序遇到配置、连接、认证或查询错误时，会返回错误并以非零状态退出。

## 编译检查

编译和格式检查不需要连接数据库。在当前目录执行：

```bash
cargo check -p influxdb3_rust_example
rustfmt --check src/main.rs
```
