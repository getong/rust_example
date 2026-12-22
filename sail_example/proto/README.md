# Spark Connect 协议来源

此目录的 `.proto` 文件原样复制自本地 Sail 源码：

- 上游：https://github.com/lakehq/sail
- 提交：`a5ef3f5b74d62aa0fbd9d78eb2b83f6e8712a2b1`
- 原始目录：`crates/sail-spark-connect/proto/spark/connect/`
- 许可证：Apache-2.0，参见本目录 `LICENSE` 及各文件的原始标注。

仅包含 `base.proto` 的传递依赖，构建时使用 `tonic-prost-build` 生成客户端，
不依赖本地 Sail workspace 或其 DataFusion、Python 等服务端依赖。
升级 Sail 后如遇协议差异，应从新版本同步这些协议文件并重新验证。
