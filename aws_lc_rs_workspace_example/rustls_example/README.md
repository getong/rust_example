# rustls + AWS-LC 抗量子密码示例

本项目包含可直接运行的 TLS 1.3 与密码原语示例。TLS 示例使用 rustls 的客户端和服务端完成真实握手、证书验证、CertificateVerify 签名验证和双向加密数据传输；TLS 记录通过内存缓冲区传递，无须监听端口、外部服务器或预先生成证书。

运行时会检查协商结果，并执行篡改、错误公钥、错误主机名等拒绝场景。检查失败会返回非零退出码，不输出私钥或共享秘密。

## 运行

在当前目录执行；本包属于上层 Cargo workspace，因此指定 `-p rustls_example`。

```bash
cargo run -p rustls_example
cargo run -p rustls_example -- all
cargo run -p rustls_example -- tls
cargo run -p rustls_example -- kem
cargo run -p rustls_example -- sign
cargo run -p rustls_example -- aead
cargo run -p rustls_example -- hash
cargo run -p rustls_example -- --help
```

选择单个 TLS 组合：

```bash
cargo run -p rustls_example -- tls x25519mlkem768 ml-dsa-65
cargo run -p rustls_example -- tls secp256r1mlkem768 ml-dsa-44
cargo run -p rustls_example -- tls mlkem768 ml-dsa-87
cargo run -p rustls_example -- tls mlkem1024 ml-dsa-87
cargo run -p rustls_example -- tls x25519mlkem768 ecdsa
```

依赖固定为 rustls **0.23.46**、aws-lc-rs **1.19.0**、rcgen **0.14.10**；SHAKE 使用 RustCrypto `sha3` 0.10 系列。rcgen 的最低 Rust 版本为 1.88，本包使用 Rust 2024 edition。首次构建 AWS-LC 需要本机 C/C++ 编译工具链及 CMake；macOS 可使用 Xcode Command Line Tools 和 CMake。

rustls、rcgen 都关闭默认 feature，显式启用 AWS-LC；rustls 只启用 TLS 1.3 需要的功能。每个连接通过 `builder_with_provider` 指定 provider，无须安装进程全局默认 provider，也不会因同一 workspace 中其他包启用 ring 而选错 provider。Cargo 的 feature 合并可能仍让构建产物包含其他后端，示例连接使用的后端由代码显式确定。

## 覆盖范围

| 类别 | 算法 | 示例位置 | 在本版本 rustls 的用途 |
| --- | --- | --- | --- |
| ML-KEM / FIPS 203 | ML-KEM-512 / 768 / 1024 | `src/kem.rs` | 独立封装、解封装；TLS 内建纯 KEM 组支持 768 / 1024 |
| 混合密钥交换 | X25519MLKEM768、secp256r1MLKEM768 | `src/tls.rs` | TLS 1.3 密钥交换 |
| 纯抗量子密钥交换 | MLKEM768、MLKEM1024 | `src/tls.rs` | TLS 1.3 密钥交换 |
| ML-DSA / FIPS 204 | ML-DSA-44 / 65 / 87 | `src/signatures.rs`、`src/tls.rs` | 独立签名、CA 签发叶证书、TLS 服务端身份认证 |
| 对称加密 | AES-256-GCM | `src/symmetric.rs`、`src/tls.rs` | 独立 AEAD、TLS 记录保护 |
| SHA-3 / FIPS 202 | SHA3-256 / 384 / 512 | `src/hashes.rs` | AWS-LC 应用层哈希 |
| SHAKE / FIPS 202 | SHAKE128 / SHAKE256 | `src/hashes.rs` | RustCrypto 应用层可扩展输出函数 |

### TLS 1.3 的实际配置

`tls` 和 `all` 默认运行 **4 种密钥交换 × 3 种 ML-DSA 认证 = 12 个组合**，再运行一个 X25519MLKEM768 + ECDSA 对照组合。

每次连接仅允许所选密钥交换组和 `TLS13_AES_256_GCM_SHA384`，双方均验证协商结果。客户端关闭会话恢复，服务端关闭会话票据，保证每次都执行完整握手。示例生成临时 CA 和独立服务端密钥，CA 与叶证书使用所选签名算法；客户端仅信任该 CA，并按 `localhost` 验证服务器证书。服务端不要求客户端证书，因此这里演示服务端认证，未配置双向 TLS。

选择 ML-DSA 时，叶证书由 ML-DSA CA 签发，服务端使用 ML-DSA 完成 TLS CertificateVerify。选择 ECDSA 时，证书及握手签名均使用传统 ECDSA；这个对照组合的抗量子能力仅覆盖密钥交换，不能称为抗量子身份认证。

每个成功组合都执行客户端请求和服务端响应，再篡改一条加密 TLS 记录，确认服务端拒绝。最后额外验证错误主机名、不可信 CA、客户端 MLKEM768 与服务端 MLKEM1024 无共同组时握手失败。

rustls 0.23.46 的 AWS-LC provider **没有内建 MLKEM512 TLS 组**。ML-KEM-512 的完整示例位于独立 KEM 模块，不自行分配 TLS 私有组编号。混合组的组合和密钥派生由 rustls 实现，示例使用内建组。

`TLS13_AES_256_GCM_SHA384` 中的 SHA384 是 **SHA-2 的 SHA-384**。这里的 TLS transcript 和 HKDF 继续遵循该套件定义；SHA-3 / SHAKE 示例用于应用层，不能把它们替换进这个套件后继续使用原套件名称。aws-lc-rs 1.19.0 没有公开通用 SHAKE API，因此 SHAKE 通过 RustCrypto 提供；它不参与 rustls provider 的实现。

### 独立 ML-KEM

`kem` 为三个参数集分别生成解封装私钥，序列化公钥并在另一方重新导入，再封装与解封装，检查双方得到相同的 32 字节共享秘密。

| 算法 | 公钥 | KEM 密文 | 共享秘密 |
| --- | ---: | ---: | ---: |
| ML-KEM-512 | 800 B | 768 B | 32 B |
| ML-KEM-768 | 1184 B | 1088 B | 32 B |
| ML-KEM-1024 | 1568 B | 1568 B | 32 B |

ML-KEM 是密钥封装机制，不能直接加密任意文件或消息，也不单独提供身份认证。正确长度但被篡改的密文触发**隐式拒绝**，解封装通常仍返回一个秘密，但它与发送方秘密不同；示例检查这个行为，并检查截断密文被拒绝。实际协议应通过规范的 KDF 派生密钥，再通过 AEAD 或协议的密钥确认发现不一致；本例的 TLS 路径由 rustls 完成这些工作。

### 独立 ML-DSA

`sign` 为 ML-DSA-44 / 65 / 87 分别生成密钥，执行 PKCS#8 导出和导入，签名、验签，并检查错误消息、篡改签名和错误公钥均被拒绝。

| 算法 | 公钥 | 签名 |
| --- | ---: | ---: |
| ML-DSA-44 | 1312 B | 2420 B |
| ML-DSA-65 | 1952 B | 3309 B |
| ML-DSA-87 | 2592 B | 4627 B |

独立签名调用 Pure ML-DSA 的消息签名接口，未手动预哈希消息。验证者需要预先可信的公钥；TLS 示例则通过本地信任的 CA 验证服务端证书。

### AES-256-GCM、SHA-3 与 SHAKE

`aead` 使用系统随机源生成 256 位密钥和 96 位 nonce，进行一次带 AAD 的 AES-256-GCM 加密和解密，并检查密文篡改与错误 AAD 被拒绝。每次执行都生成新密钥；同一密钥下加密时 nonce 必须唯一。多次使用同一 nonce 进行解密检查不属于加密 nonce 复用。

`hash` 检查消息 `abc` 的 SHA3-256 / 384 / 512 和 SHAKE128 / 256 已知答案，同时展示 SHA-3 分段更新和 SHAKE256 连续读取两段输出。SHAKE128 输出 32 字节，SHAKE256 输出 64 字节。SHAKE 不是加密，也不是直接用于口令存储的函数；增加输出长度不能无限提高其安全强度。

抗量子密钥交换解决传输秘密建立问题，ML-DSA 解决签名与身份认证问题，AES-GCM 解决数据机密性和完整性问题，哈希/XOF 负责相应的摘要与派生用途。各层需要分别选择和验证。理想 Grover 模型常将 AES-256 的密钥穷举复杂度估为约 2^128 次量子查询；哈希的原像与碰撞安全是不同问题，不能把所有哈希的抗量子安全都简单归纳成“位数除以二”。本例使用标准算法不代表该构建已获得 FIPS 模块认证。

## 验证命令

```bash
cargo fmt -p rustls_example --check
cargo clippy -p rustls_example --all-targets -- -D warnings
cargo run -p rustls_example -- all
```

示例自身包含运行时检查；所有检查通过时退出码为 0。`tls` 的输出列出实际协商的密钥交换组、限定的套件、证书认证算法和握手传输字节数。字节数取决于证书和握手编码，不是性能或带宽基准。

## 参考

- [rustls 0.23.46 AWS-LC provider](https://docs.rs/rustls/0.23.46/rustls/crypto/aws_lc_rs/index.html)
- [aws-lc-rs 1.19.0 KEM](https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/kem/index.html)
- [aws-lc-rs 1.19.0 signature](https://docs.rs/aws-lc-rs/1.19.0/aws_lc_rs/signature/index.html)
- [rcgen 0.14.10](https://docs.rs/rcgen/0.14.10/rcgen/)
- [RustCrypto SHA-3 / SHAKE](https://docs.rs/sha3/0.10.9/sha3/)
- [NIST FIPS 203](https://csrc.nist.gov/pubs/fips/203/final)、[FIPS 204](https://csrc.nist.gov/pubs/fips/204/final)、[FIPS 202](https://csrc.nist.gov/pubs/fips/202/final)
