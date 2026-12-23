# PostgreSQL → Debezium → Kafka → Rust → Redis

这个示例使用 PostgreSQL 逻辑复制捕获 `public.users` 的变化，Debezium 将事件写入 Kafka 的 `cdc.public.users`，Rust 消费者用 `rdkafka` 接收事件，再把用户 JSON 写入 Redis 的 `user:{id}`。

首次启动会同步已有数据，后续同步 INSERT、UPDATE、DELETE。全套服务均可运行在 Docker 内，也可以只在宿主机运行 Rust 消费者。

同步方向固定为 **PostgreSQL → Debezium → Kafka → Rust → Redis**。PostgreSQL 是数据源，Redis 保存用户缓存；直接修改 Redis 不会写回 PostgreSQL。后续同一用户的 PostgreSQL UPDATE 事件会重新生成该用户的 Redis 缓存，DELETE 事件会删除缓存。

## 一键运行

需要 Docker Engine / Docker Desktop、Docker Compose v2+ 和 `jq`。首次启动会下载镜像并编译 Rust，建议给 Docker 分配至少 4 GB 内存。

```bash
cd debezium_rdkafka_example
bash scripts/up.sh
bash scripts/smoke-test.sh
```

默认启动五个容器：`postgres`、`redis`、`kafka`、`connect`（Debezium）和 `consumer`（Rust）。消费者属于 Compose 的默认服务，无需额外启用 profile。

启动脚本会等待 PostgreSQL、Redis、Kafka 和 Kafka Connect 就绪，以 PUT 方式注册或更新 `postgres-users` 连接器，等待连接器及任务进入 RUNNING，再构建消费者并统一启动全部 Compose 服务。结束前逐一检查所需容器是否运行及健康；任何阶段失败都会以非零状态退出，并打印容器状态和最近日志。只有显式传入 `--infra-only` 时才跳过启动 Rust 消费者。普通启动保留已有数据；显式传入 `--reset` 会先删除本 Compose 项目的 PostgreSQL、Kafka、Redis 数据卷再重新初始化。

启动脚本的回归检查可执行 `bash scripts/test-up.sh`，它使用模拟 Docker 命令验证完整启动、基础设施模式、容器缺失 / 退出 / 不健康、构建失败、连接器失败、显式重置与失败处理、参数校验，不访问真实 Docker daemon。

验证脚本依次检查初始快照中的 Alice、插入测试用户、修改测试用户、删除测试用户；每一步等待 Redis 中的结果。它保留 `id=900001` 用于测试，并在成功后删除该行；请在这个示例数据库内运行。

```text
PASS user:1 => {"id":1,"name":"Alice","email":"alice@example.com"}
PASS user:900001 => {"id":900001,"name":"CDC Demo","email":"cdc-demo@example.com"}
PASS user:900001 => {"id":900001,"name":"CDC Updated","email":"cdc-updated@example.com"}
PASS user:900001 => (deleted)
```

## 文件与组件

| 文件 | 作用 |
| --- | --- |
| `compose.yaml` | PostgreSQL 19.0、Redis 8.12.2、Kafka 4.4.0 KRaft、Debezium Connect 3.8.0.Final、Rust 消费者 |
| `docker/postgres/init.sql` | 建表、种子数据、复制用户、publication |
| `docker/connect/postgres.json` | PostgreSQL CDC 连接器配置 |
| `src/event.rs` | 解析快照、增删改、tombstone；解析单元测试 |
| `src/main.rs` | 单分区顺序消费、Redis 应用后手动提交 offset |
| `src/ordering.rs` | 校验 CDC topic 必须只有 partition 0 |
| `src/sink.rs`、`src/apply_change.lua` | 原子更新用户缓存和应用位点，防止旧事件覆盖新值 |
| `tests/redis_sink.rs` | Redis CRUD、重放、并发过期写入与大 offset 的集成测试 |
| `examples/cdc_demo.rs` | CRUD、连续更新、主键变更及 Kafka 事件顺序的完整链路验证 |
| `scripts/up.sh` | 启动服务并注册连接器，支持 `--infra-only`、`--reset` |
| `scripts/register-connector.sh` | 单独注册或更新连接器并等待 RUNNING |
| `scripts/smoke-test.sh` | 验证快照、INSERT、UPDATE、DELETE 的完整链路 |
| `scripts/test-up.sh` | 无需启动 Docker 的启动脚本回归检查 |
| `scripts/down.sh` | 停止服务，传 `--volumes` 可清除示例数据 |

容器内使用 `postgres:5432`、`kafka:9092`、`redis:6379`、`connect:8083`。宿主机默认端口如下，所有端口只绑定 `127.0.0.1`：

| 服务 | 宿主机地址 |
| --- | --- |
| PostgreSQL | `localhost:15432`，数据库 `app`，用户名 / 密码 `postgres` / `postgres` |
| Redis | `localhost:16379` |
| Kafka | `localhost:19092` |
| Kafka Connect REST | `localhost:18083` |

端口冲突时复制 `.env.example` 为 `.env` 后修改端口；Compose 会自动读取。Kafka 为容器和宿主机分别配置 advertised listener。

## Docker 镜像升级

PostgreSQL 18+ 官方镜像使用按主版本区分的数据目录；当前 PostgreSQL 19 镜像的 `PGDATA` 为 `/var/lib/postgresql/19/docker`。Compose 将持久卷挂载到 `/var/lib/postgresql`。沿用旧挂载点 `/var/lib/postgresql/data` 会导致新版入口脚本拒绝启动。

本示例不提供 PostgreSQL 17 数据兼容或迁移。升级主版本且旧数据可丢弃时，执行一次重置启动。**这会删除本 Compose 项目的 PostgreSQL、Kafka、Redis 全部数据**，重新创建示例表、Alice / Bob 种子数据和 CDC 快照。同步清空 Kafka 的连接器位点及 Redis 缓存，避免新库沿用旧库的 WAL 位置或缓存。

```bash
bash scripts/up.sh --reset
bash scripts/smoke-test.sh
```

后续直接运行 `bash scripts/up.sh`，保留新数据。需要在宿主机运行消费者时，可组合使用 `bash scripts/up.sh --reset --infra-only`。

## Rust 业务端使用例子

`examples/cdc_demo.rs` 配合现有消费者运行，通过 `tokio-postgres` 写 PostgreSQL，再轮询 Redis 验证真实 CDC 结果。示例只向 PostgreSQL 写数据，Redis 的变化由现有 Kafka 消费者完成。

这里的 PostgreSQL INSERT / UPDATE / DELETE 是业务端生成源数据变更的测试操作，Redis GET 只用于核对同步结果。消费者 `src/main.rs` 仅连接 Kafka 和 Redis；`tokio-postgres` 放在 `[dev-dependencies]` 中供测试例子使用，没有实现 Redis → PostgreSQL 的同步。

```bash
bash scripts/up.sh
cargo run -p debezium_rdkafka_example --example cdc_demo
```

示例使用数据库生成的用户 ID 和唯一邮箱，可重复执行，也不依赖 Alice 等种子数据。它验证 INSERT、UPDATE、SELECT / GET 结果一致、单个事务内连续 32 次更新、DELETE 后以相同主键重新 INSERT，以及主键 UPDATE 后旧 Redis key 删除、新 key 创建。另用独立 Kafka 审计消费者从测试前的末尾 offset 开始读取，逐项比较全部 39 个行事件与 PostgreSQL 写入序列，忽略 tombstone；不修改业务消费组位点。测试成功后删除测试行；失败时尝试按主键和唯一邮箱清理，包括主键已经改变的情况。

输出示意（ID 和邮箱每次不同）：

```text
Created demo user id=3; observing Redis key user:3
PASS INSERT: user:3 => {"email":"cdc-demo-...@example.com","id":3,"name":"Rust CDC Demo"}
PASS UPDATE: user:3 => {"email":"updated-cdc-demo-...@example.com","id":3,"name":"Rust CDC Updated"}
PASS READ (PostgreSQL SELECT / Redis GET): user:3 => ...
PASS 32 UPDATES IN ONE TRANSACTION: user:3 => ...
PASS DELETE: user:3 => (deleted)
PASS REINSERT SAME PRIMARY KEY: user:3 => ...
PASS PRIMARY KEY UPDATE: OLD KEY DELETED: user:3 => (deleted)
PASS PRIMARY KEY UPDATE: NEW KEY CREATED: user:4 => ...
PASS FINAL DELETE: user:4 => (deleted)
PASS ORDER: all 39 row events match PostgreSQL write order
CDC demo passed: CRUD, rapid updates, primary key changes and Kafka event order verified.
```

可通过环境变量指定地址和等待时限，默认连接本示例的宿主机映射端口；此例子不会自动加载 `.env`：

```bash
POSTGRES_URL=postgres://postgres:postgres@127.0.0.1:15432/app \
REDIS_URL=redis://127.0.0.1:16379/ CDC_WAIT_TIMEOUT_SECS=30 \
  cargo run -p debezium_rdkafka_example --example cdc_demo
```

如果消费者设置了 `REDIS_KEY_PREFIX`，本例子也应设置相同前缀。Kafka 审计消费者默认连接 `127.0.0.1:19092` 的 `cdc.public.users`，可通过 `KAFKA_BROKERS` / `KAFKA_TOPIC` 调整。无需 Rust 编译环境时，仍可使用现有脚本：`bash scripts/smoke-test.sh`。

单独验证 Redis 原子应用与旧消息保护（需要 Redis，使用独立临时 key 并自动清理）：

```bash
cargo test -p debezium_rdkafka_example --test redis_sink -- --ignored
```

## 手动操作

```bash
docker compose logs -f consumer
docker compose logs -f connect
curl -fsS localhost:18083/connectors/postgres-users/status | jq .

docker compose exec postgres psql -U postgres -d app
```

在 psql 中执行：

```sql
INSERT INTO public.users (name, email) VALUES ('Carol', 'carol@example.com');
UPDATE public.users SET name = 'Carol Updated' WHERE email = 'carol@example.com';
DELETE FROM public.users WHERE email = 'carol@example.com';
```

另开终端检查缓存：

```bash
docker compose exec redis redis-cli --scan --pattern 'user:*'
docker compose exec redis redis-cli GET user:1
docker compose exec kafka /opt/kafka/bin/kafka-console-consumer.sh \
  --bootstrap-server kafka:9092 --topic cdc.public.users --from-beginning
```

## 在宿主机运行 Rust

需要支持 Rust edition 2024 的工具链，以及 C/C++ 编译器、CMake、Make。`rdkafka` 使用 `cmake-build` 编译 librdkafka，无需预装 librdkafka。

```bash
bash scripts/up.sh --infra-only
docker compose stop consumer
cargo run -p debezium_rdkafka_example
```

若之前启动过容器消费者，先执行上述 `stop consumer`，让本地消费者独占相同消费组。另开终端执行 `bash scripts/smoke-test.sh` 验证。

| 环境变量 | 默认值 |
| --- | --- |
| `KAFKA_BROKERS` | `127.0.0.1:19092` |
| `KAFKA_TOPIC` | `cdc.public.users` |
| `KAFKA_GROUP_ID` | `users-redis-cache` |
| `REDIS_URL` | `redis://127.0.0.1:16379/` |
| `REDIS_KEY_PREFIX` | `user:` |
| `RUST_LOG` | `info` |

宿主机运行的 Rust 直接读取环境变量，不会自动加载 `.env`。如果调整了 Compose 端口，请同时设置，例如：

```bash
KAFKA_BROKERS=127.0.0.1:29092 REDIS_URL=redis://127.0.0.1:26379/ \
  cargo run -p debezium_rdkafka_example
cargo test -p debezium_rdkafka_example
```

## 事件与可靠性

连接器使用 `pgoutput`，初始化 SQL 预先创建 publication，`debezium` 复制用户仅获得复制与查询所需权限。`REPLICA IDENTITY FULL` 让 UPDATE / DELETE 携带旧行；首次快照使用 `snapshot.mode=initial`。初始化 SQL 只在 PostgreSQL 数据卷为空时执行。

Kafka key / value 都使用关闭 schema 的 JSON converter，没有启用 unwrap SMT，因此 Rust 接收到原始 Debezium envelope：

```json
{
  "before": null,
  "after": {"id": 3, "name": "Carol", "email": "carol@example.com"},
  "op": "c"
}
```

| Debezium op | Rust 行为 |
| --- | --- |
| `r` / `c` / `u` | 将 `after` 序列化为 JSON，执行 `SET user:{id} ...` |
| `d` | 从 `before.id` 或 Kafka key 读取主键，执行 `DEL user:{id}` |
| Kafka null value（tombstone） | 不修改用户 key，仅推进 Redis 应用位点，再提交 Kafka offset |

SQL `SELECT` 是读取，不产生 CDC 变更事件；Redis 端对应 `GET user:{id}`。Debezium 的 `r` 表示初始快照读取，不是每次执行 SQL SELECT。同步存在异步延迟，示例会等待 Redis 内容与 PostgreSQL 查询结果一致。

连接器仅运行一个任务，显式启用生产者幂等写入、`acks=all` 和 `max.in.flight.requests.per.connection=1`。注册脚本预建并检查 topic 只有一个分区；Rust 启动时再次校验，并拒绝处理其他分区。顺序按 PostgreSQL 逻辑复制流中的事务提交及行事件顺序定义，不按并发客户端发出 SQL 的时间定义。

消费者关闭自动提交和自动 offset 存储，逐条等待“Redis 应用 → 同步提交 Kafka offset”完成后才取下一条，不并行应用事件。Lua 脚本将 SET / DEL 与应用位点更新放在同一次原子执行中，位点 key 为 `user:__cdc:cdc.public.users:0`（受前缀和 topic 配置影响）。已经应用或更旧的 offset 不再修改缓存，防止提交失败重放、重试或消费者交接期间的旧请求覆盖新状态。offset 使用固定 20 位十进制字符串比较，避免 Lua 浮点数在大整数上丢失精度。

Redis 连接有超时与自动重连，写入失败最多重试 5 次，最终失败或事件解析失败时进程退出，不继续提交后续消息。Docker 会在进程失败时重启；遇到无法解析的事件，需要修复数据或代码后继续。

Kafka 消费仍为 **at-least-once**：Redis 写成功、Kafka offset 提交前崩溃，会重新读取同一事件；Redis 应用位点使重复事件不再改写用户 key。Kafka、PostgreSQL 和 Redis 使用持久数据卷，Redis AOF 配置 `appendfsync always` 方便演示恢复，但两个系统之间没有分布式事务，也不提供跨多行事务的原子同步。

示例仅维护这一个表的最终状态，不同步 TRUNCATE（连接器跳过 `t`），也不实现 DDL 演进。请保持 topic 为一个分区，并保留用户缓存与 Redis 应用位点的一致性，不要单独删除其中一项。若 Redis 数据丢失而消费组 offset 仍保留，仅重启消费者不会重建缓存；若删除重建 Kafka topic，也不能沿用旧 Redis 应用位点。本地示例需要整体重建时使用 `bash scripts/up.sh --reset`，它会清除本项目所有数据并重新快照。

这里的账号和明文协议仅用于本地示例。

## 停止与重置

```bash
bash scripts/down.sh
```

默认保留数据，下次启动继续读取原有 replication slot 和 Kafka offset。下面的命令会删除**本示例的所有持久数据**，适合重新验证首次快照：

```bash
bash scripts/down.sh --volumes
bash scripts/up.sh
```
