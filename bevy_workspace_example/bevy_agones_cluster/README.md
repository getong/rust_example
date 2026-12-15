# Bevy + Agones 动态游戏集群

这是 workspace 内独立的无窗口 Bevy 游戏服务器项目，使用已有的 Bevy 0.20.1 和 Agones Rust SDK 1.62.0。默认启用 Cargo 的 `k8s` feature。

每个 GameServer Pod 承载一个房间，运行 30 Hz 权威 ECS 模拟、10 Hz UDP 状态广播。示例玩家在二维场地内移动，房间最多 8 人；人数和生命周期可配置。

```mermaid
flowchart LR
  Operator[分配工具 clusterctl] -->|GameServerAllocation| K8s[Kubernetes API / Agones]
  K8s -->|Ready → Allocated + 房间凭证| Sidecar[Agones SDK sidecar]
  Sidecar <-->|Ready / Health / Shutdown / 状态同步| Bevy[Bevy 房间 ECS]
  Player[游戏客户端] <-->|节点地址 + 动态 UDP 端口| Bevy
  Autoscaler[FleetAutoscaler] -->|保留 2 个 Ready 房间，上限 10 个| Fleet[Fleet]
  Fleet -->|创建和回收 Pod| Bevy
```

这里的“动态集群”指一个 Kubernetes 集群内游戏房间的水平扩缩容。一个房间始终由一个 Bevy 进程模拟；不包含同一世界跨 Pod 的实体迁移，也不包含 Agones 多 Kubernetes 集群分配。

## 目录

| 文件 | 用途 |
| --- | --- |
| `src/server.rs` | Bevy ECS、UDP 输入、模拟、快照、健康和退出 |
| `src/cluster.rs` | Agones SDK、分配状态同步、Ready/Health/Shutdown |
| `src/room.rs` | 分配、等待玩家、空房回收和对局到期策略 |
| `src/bin/clusterctl.rs` | 房间分配和自动移动的演示客户端 |
| `deploy/` | Namespace、Fleet、FleetAutoscaler、分配权限、Kustomize |
| `tests/local_session.rs` | 启动真实服务端的 UDP 集成测试 |

## 本地运行

在 workspace 根目录，终端一：

```bash
cargo run -p bevy_agones_cluster --bin cluster-server -- --local
```

终端二、三分别加入同一房间：

```bash
cargo run -p bevy_agones_cluster --bin clusterctl -- local alice 15
cargo run -p bevy_agones_cluster --bin clusterctl -- local bob 15
```

客户端自动发送移动输入，打印游戏 tick、人数和自身位置，运行指定秒数后离开。本地凭证固定为 `local`。最后一个玩家离开 15 秒后服务端退出；没有玩家加入时 60 秒退出。

需要移除 Agones SDK 依赖时，两个命令都可以添加 `--no-default-features`。服务端此时必须使用 `--local`：

```bash
cargo run -p bevy_agones_cluster --no-default-features --bin cluster-server -- --local
```

## 部署 Kubernetes

需要可访问的 Kubernetes 集群、kubectl、Helm、Docker，以及 Rust SDK 构建所需的 `protoc`。镜像中已安装 `protoc`，本地默认 feature 构建需要系统自行提供。Rust 版本须满足 Bevy 的 MSRV（本项目当前依赖为 1.97.1）。

先确认要操作的集群：

```bash
kubectl config current-context
kubectl cluster-info
```

新集群中安装与 Rust SDK 相同版本的 Agones；已有 Agones 的集群先确认版本，不需要重复安装：

```bash
helm repo add agones https://agones.dev/chart/stable
helm repo update
helm upgrade --install agones agones/agones \
  --namespace agones-system --create-namespace \
  --version 1.62.0 --wait --timeout 10m
kubectl get crd fleets.agones.dev fleetautoscalers.autoscaling.agones.dev \
  gameserverallocations.allocation.agones.dev
```

从 workspace 根目录构建镜像：

```bash
docker build -f bevy_agones_cluster/Dockerfile -t bevy-agones-cluster:dev .
```

本地 kind 集群可以导入镜像，非默认集群要传入实际名称：

```bash
kind load docker-image bevy-agones-cluster:dev --name kind
```

远程集群需要将镜像推送到节点可访问的仓库，并在 `deploy/kustomization.yaml` 中设置对应的 `newName` 和 `newTag`。镜像架构须与游戏节点匹配；Apple Silicon 构建给 amd64 节点时可使用 Docker Buildx 的 `--platform linux/amd64`。

渲染、部署和检查 Ready 容量：

```bash
kubectl kustomize bevy_agones_cluster/deploy
kubectl apply -k bevy_agones_cluster/deploy
kubectl -n bevy-games get fleet,fas,gs
kubectl -n bevy-games wait --for=jsonpath='{.status.readyReplicas}'=2 \
  fleet/bevy-arena --timeout=180s
```

客户端通过分配结果中的节点地址和动态 UDP 端口连接。需在游戏节点的防火墙、安全组和本地容器网络中放通 Agones 配置的游戏端口范围；默认安装通常为 `7000–8000/UDP`，自定义安装以实际范围为准。`kubectl port-forward` 不转发 UDP。在 kind、Docker Desktop、NAT 网络中，客户端必须能路由到分配地址，否则应从集群可达的网络运行客户端，或配置节点网络与端口映射。

## 分配和进入房间

`clusterctl allocate` 是开发/运营侧的分配工具，使用当前 kubectl context 的身份创建 `GameServerAllocation`，不会自动创建新的 Kubernetes context。

```bash
cargo run -p bevy_agones_cluster --bin clusterctl -- allocate > /tmp/bevy-room.json
cat /tmp/bevy-room.json
cargo run -p bevy_agones_cluster --bin clusterctl -- play /tmp/bevy-room.json alice 20
```

再开一个终端，使用同一个连接文件加入同一房间：

```bash
cargo run -p bevy_agones_cluster --bin clusterctl -- play /tmp/bevy-room.json bob 20
```

创建不同房间时重新执行 `allocate`，保存到不同文件；不要为同一局的每位玩家分别分配房间。连接文件包含 `game_server`、`address`、`port` 和随机房间凭证，应只交给该局玩家。

分配请求通过 `agones.dev/fleet=bevy-arena` 选择一个 Ready GameServer，并原子写入 `bevy.example.com/session-token` annotation。服务端每秒通过 SDK 同步状态，看到 Allocated 后才接受携带该凭证的 Join。客户端会重试 Join，以覆盖这段状态同步延迟。分配失败时工具返回非零状态；等待 Ready 容量恢复再重试。

分配 API 的 `UnAllocated` 结果不会创建一个待处理房间。达到总量上限、节点资源不足、镜像启动失败或所有服务器均已分配时，不能立即获得新房间。

`deploy/rbac.yaml` 提供 `bevy-matchmaker` ServiceAccount，只允许创建当前命名空间的 `gameserverallocations`。未来接入匹配服务时使用这个身份；示例当前不部署 HTTP 匹配网关，玩家运行 `play` 不需要 Kubernetes 权限。

## 验证扩缩容

```bash
kubectl -n bevy-games get fleet,fas,gs -w
```

另一个终端逐个分配三个房间：

```bash
cargo run -p bevy_agones_cluster --bin clusterctl -- allocate > /tmp/bevy-room-1.json
cargo run -p bevy_agones_cluster --bin clusterctl -- allocate > /tmp/bevy-room-2.json
```

等待 `readyReplicas` 补回 2，再分配第三个：

```bash
cargo run -p bevy_agones_cluster --bin clusterctl -- allocate > /tmp/bevy-room-3.json
```

Buffer 策略会尝试保持 `Allocated 数量 + 2` 个副本，并限制总副本为 2–10。三个已分配房间都未结束时，预期最终为 3 个 Allocated、2 个 Ready。没有人加入时，60 秒后这些已分配房间调用 SDK Shutdown，Fleet 补齐并由 Autoscaler 收敛回 2 个空闲房间。分配和伸缩有控制器延迟，不能假定连续瞬间请求都成功。

FleetAutoscaler 扩缩游戏 Pod。Kubernetes 工作节点扩缩容需要集群另行配置 Cluster Autoscaler 或 Karpenter；这个示例没有自动创建云主机。

## 生命周期与配置

| 变量 | 默认值 | 含义 |
| --- | --- | --- |
| `GAME_BIND` | `0.0.0.0:7777` | 游戏 UDP 监听地址 |
| `MAX_PLAYERS` | `8` | 每个房间人数上限，允许 1–16 |
| `SESSION_MAX_SECONDS` | `300` | 从分配开始计算的对局上限 |
| `SESSION_JOIN_SECONDS` | `60` | 分配后始终无人加入时回收 |
| `SESSION_EMPTY_SECONDS` | `15` | 曾有玩家加入，之后空房多久回收 |
| `PLAYER_TIMEOUT_SECONDS` | `10` | 多久没有玩家消息即移除玩家 |
| `RUST_LOG` | Bevy 默认日志级别 | 日志过滤，例如 `info` |

时间参数必须为有限正数。`AGONES_SDK_GRPC_HOST` 和 `AGONES_SDK_GRPC_PORT` 由 SDK 读取，正常部署使用 sidecar 注入的值。

Ready 的备用房间不计算对局超时。重复的 Allocated 状态不会延长对局时间。已处于 Allocated 状态的进程启动时不会再次调用 Ready。空房、无人加入、对局到期以及 SIGINT/SIGTERM 都会进入退出流程；集群模式调用 SDK Shutdown 后退出。

SDK 在独立 Tokio 工作线程处理 I/O。健康消息由 Bevy Update 每 2 秒驱动，因此主循环卡死不会继续被后台定时器伪装为健康。SDK 调用有超时，控制通道有容量上限。UDP 单帧最多处理 256 个包，每包上限 4096 字节；输入只允许有限数值，服务器限制移动速度和场地边界。

当前 UDP 是演示协议，没有实现可靠传输、传输加密或对局状态持久化。节点故障会丢失该进程内的对局状态。正式游戏可在保留 ECS/Agones 生命周期的基础上替换为 Lightyear 等网络层。

## 检查与测试

```bash
cargo build --locked -p bevy_agones_cluster --bins
cargo test --locked -p bevy_agones_cluster --all-targets
cargo test --locked -p bevy_agones_cluster --no-default-features --all-targets
cargo clippy --locked -p bevy_agones_cluster --all-targets -- -D warnings
```

单元测试覆盖 Ready 容量、重复分配和空房重连策略；UDP 集成测试实际启动服务端，覆盖错误凭证、重复 Join、人数限制、移动、离开、断线超时及无人加入后的回收。Unix 上还使用 kubectl 替身验证分配 API 契约、凭证传递、容量不足、权限失败和无效端口；这些离线测试不替代真实集群验证。

删除本示例资源：

```bash
kubectl delete -k bevy_agones_cluster/deploy
```

这会删除 `bevy-games` 命名空间和其中的对局，只适用于该命名空间专用于本示例的情况。

## 官方参考

- [Agones Fleet](https://agones.dev/site/docs/reference/fleet/)
- [FleetAutoscaler](https://agones.dev/site/docs/reference/fleetautoscaler/)
- [GameServerAllocation](https://agones.dev/site/docs/reference/gameserverallocation/)
- [Agones SDK](https://agones.dev/site/docs/guides/client-sdks/)
