# 后量子保密策略

本工作区的四个示例统一通过 `iroh-pq` 创建 iroh endpoint。
其目标是加强传输内容的保密性，尤其是防范保存今天的密文、将来再解密的攻击。
这项改动不代表整个系统已经具备后量子身份认证。

## 各项目覆盖范围

| 项目 | 使用同一策略保护的连接 |
| --- | --- |
| `listen` | 所有接受的 iroh QUIC 连接 |
| `iroh_local_swarm_discovery_example` | blob 提供端与下载端 |
| `iroh_mainline_kad` | request、gossip、blob 提供端与下载端 |
| `iroh_relay_example` | 应用客户端与应用服务端之间的端到端 QUIC，包括经 relay 转发的连接 |

`iroh-pq` 使用 iroh 的 `Builder::crypto_provider`，显式配置 rustls 的 AWS-LC 后端，
仅允许 `X25519MLKEM768`。该组组合传统 X25519 与 ML-KEM-768。
没有传统密钥交换的回退选项；只支持 X25519 或椭圆曲线组的对端无法建立连接。
工作区统一依赖并启用 `tls-aws-lc-rs`，单独编译项目也会获得同一策略。
`iroh_mainline_kad` 保留的 `tls-ring` 兼容 feature 不能覆盖显式设置的 provider。

对称密码套件保持上游经过实现验证的默认设置，其中优先使用 AES-256-GCM。
保留 QUIC Initial 必需的 AES-128-GCM 支持；Initial 包并不提供应用内容的保密性。
不自定义密钥封装、密钥派生或数据加密协议。

iroh QUIC endpoint 显式关闭 TLS 密钥日志及其客户端 TLS 会话票据缓存。
本工作区的应用连接不使用 0-RTT，也不通过会话恢复绕过新的混合密钥交换。

## 部署兼容性

该 provider 同样用于 endpoint 连接 HTTPS relay、Pkarr 和其他使用 endpoint TLS
配置的服务。这些服务也必须支持 `X25519MLKEM768`。不兼容时应升级服务或使用
兼容的自建服务，不能为恢复连接添加传统组或跳过证书验证。
公共 relay 和默认地址发现服务的兼容性需要在部署环境验证。

`iroh_relay_example` 的本地 relay 采用 HTTP 转发端到端加密的 QUIC 数据。
HTTP 这一层本身没有 TLS，也没有获得后量子握手保护；中继能够观察连接元数据。
应用内容的后量子密钥交换发生在客户端与应用服务端之间。

## 身份、发现和文件的边界

- iroh 的 EndpointId 和握手认证仍依赖 Ed25519。混合密钥交换没有将它替换为
  ML-DSA 等后量子签名，因此不能宣称可抵抗拥有量子签名伪造能力的主动攻击者。
- Mainline BEP44 仍使用 Ed25519。DHT 记录是公开发现元数据，未作内容加密；
  endpoint id、IP、节点名、blob hash 等不应被当作机密。
- BEP44 的签名格式及 1000 字节值限制不适合直接塞入后量子签名。
  若需要后量子身份保证，需要另行设计兼容的信任根、带外公钥固定及认证协议。
- blob 在内存、存储目录、导出文件和终端日志中的数据没有因为 TLS 加固而获得
  静态加密。blob ticket、hash 和 gossip topic 也不构成访问授权。

普通 DHT 命令现在必须显式传入 `--cluster-secret`，不再使用公开固定的默认私钥。
先生成一个随机的 32 字节种子，再安全地分发给同一集群的参与者：

```bash
CLUSTER_SECRET=$(openssl rand -hex 32)
cargo run -p iroh_mainline_kad -- server --cluster-secret "$CLUSTER_SECRET"
```

命令行参数可能出现在本机进程列表中，示例运行时也应控制本机访问权限。
`local-demo` 在每次运行时生成新的随机集群身份，同一进程内共享该身份。
`ClusterIdentity::default()` 同样生成新的身份；跨进程需要显式使用同一密钥。
更改已有集群密钥会改变其 DHT target，需要所有成员同步更新。

## 验证

```bash
cargo test -p iroh-pq
cargo test --workspace
cargo run -p iroh_relay_example -- demo
cargo run -p iroh_mainline_kad -- local-demo
```

握手测试使用真实 loopback QUIC，检查双方实际协商的组，并双向传输数据；
另外分别验证服务端和客户端拒绝仅支持传统 X25519 的对端。
relay 集成测试覆盖真实自建 relay、空消息、Unicode、最大消息、超长消息和 ALPN 拒绝。

## 参考

- iroh 1.7 的 `Builder::crypto_provider` 文档及其强制混合组示例：
  https://docs.rs/iroh/1.7.0/iroh/endpoint/struct.Builder.html#method.crypto_provider
- rustls 的 AWS-LC 加密后端：
  https://docs.rs/rustls/0.23.49/rustls/crypto/aws_lc_rs/index.html
- ML-KEM 标准 NIST FIPS 203：
  https://csrc.nist.gov/pubs/fips/203/final
