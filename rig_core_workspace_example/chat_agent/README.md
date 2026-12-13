# DeepSeek + Qdrant Chat Agent

使用 `rig-core` 调用 DeepSeek，通过 `qdrant-client` 连接参考项目的 UE58 文档和源码知识库。
DeepSeek 按需调用 `search_ue58` 工具，流程为：生成检索问题 → embedding → Qdrant 向量检索 → 将结果返回 DeepSeek → 输出带来源的回答。
普通聊天直接回答；支持多轮追问、清空会话、单次命令行提问和纯聊天模式。

## 1. 准备知识库和 embedding 服务

复用 `../../qdrant_workspace_example` 的数据和服务：

- Qdrant gRPC 默认地址为 `http://localhost:6334`；HTTP 管理接口为 `6333`。
- `qdrant_load_hf_file` 已导入 `ue58_rag_docs` 和/或 `ue58_rag_engine`。只使用文档时可以仅导入 docs；源码问题需要 engine。
- 使用与入库相同的 `Qwen/Qwen3-Embedding-0.6B` 模型和池化方式，默认无名称、1024 维向量。

在另一个终端启动参考项目已有的 embedding 服务：

```sh
cd ../../qdrant_workspace_example/qdrant_search_ue_example
uv run --script embedding_server.py
```

等待模型加载完成，然后检查：

```sh
curl --noproxy '*' --fail http://127.0.0.1:8000/health
```

设置 `EMBEDDING_URL` 不会自动启动模型服务。DeepSeek 负责聊天和工具决策；查询向量由独立的 embedding 服务生成。
Agent 按需读取集合和检索数据，不创建集合、导入数据或保存聊天记录到 Qdrant。

## 2. 配置

在当前 `chat_agent` 目录：

```sh
cp .env.example .env
```

编辑 `.env`，填入真实的 `DEEPSEEK_API_KEY`。程序始终读取本包目录的 `.env`，所以从工作区根目录运行也有效；已设置的环境变量优先。
`.env` 已加入本包 `.gitignore`。

| 配置 | 默认值 | 说明 |
| --- | --- | --- |
| `DEEPSEEK_API_KEY` | 必填 | DeepSeek API key |
| `DEEPSEEK_MODEL` | `deepseek-v4-flash` | 可修改为账号可用且支持工具调用的模型 |
| `DEEPSEEK_BASE_URL` | `https://api.deepseek.com` | Chat API 基础地址，程序追加 `/chat/completions` |
| `REQUEST_TIMEOUT_SECS` | `120` | 每个 HTTP/gRPC 请求的超时秒数，1–3600 |
| `QDRANT_URL` | `http://localhost:6334` | Qdrant gRPC 地址 |
| `QDRANT_API_KEY` | 空 | 可选，Qdrant Cloud 等服务需要 |
| `QDRANT_DOCS_COLLECTION` | `ue58_rag_docs` | docs 分区集合 |
| `QDRANT_ENGINE_COLLECTION` | `ue58_rag_engine` | engine 分区集合 |
| `QDRANT_TOP_K` | `5` | 每次检索结果数，1–10 |
| `QDRANT_CHUNK_CHARS` | `3000` | 每条结果最多发送的正文字符数，1–10000 |
| `EMBEDDING_URL` | `http://127.0.0.1:8000/v1/embeddings` | 完整的 OpenAI 兼容 embeddings 端点 |
| `EMBEDDING_MODEL` | `Qwen/Qwen3-Embedding-0.6B` | 必须与入库模型一致；仅维度相同不够 |
| `EMBEDDING_DIMENSION` | `1024` | 期望向量维度，1–65536；检索前校验集合和响应维度 |
| `EMBEDDING_API_KEY` | 空 | 可选，embedding 服务的独立凭证 |
| `EMBEDDING_INSTRUCTION` | UE 问题检索任务描述 | 自动加 `Instruct: ...\nQuery: ...`；设为空可关闭前缀 |
| `CHAT_HISTORY_TURNS` | `10` | 保留的已完成对话轮数，1–100 |
| `AGENT_MAX_TOOL_ROUNDS` | `4` | 每个问题最多执行的工具调用轮数，1–16 |

本机 HTTP 服务自动绕过代理，远程服务使用正常代理设置。集合须使用无名称 dense 向量，payload 正文字段为 `text`，来源字段与参考导入项目一致。

## 3. 运行

在 `chat_agent` 目录或父级 Rust 工作区运行：

```sh
cargo run -p chat_agent
cargo run -p chat_agent -- --ask 'UE5.8 中如何声明和使用多播委托？请给出来源。'
cargo run -p chat_agent -- --ask '查找 FIntMargin 的源码实现，解释水平边距如何计算。'
```

无需 Qdrant 和 embedding 的纯聊天：

```sh
cargo run -p chat_agent -- --chat-only
cargo run -p chat_agent -- --chat-only --ask '用中文解释 Rust 的所有权'
cargo run -p chat_agent -- --help
```

交互命令为 `/help`、`/clear`、`/exit`，也支持 `exit`、`quit`、EOF 和 Ctrl+C。
`--ask` 的回答输出到 stdout，检索进度和错误输出到 stderr，可将回答重定向到文件。

回答中的 `[ue58_rag_docs:42]` 表示集合和 Qdrant point ID，结果还带有原始 chunk ID、标题、URL、源码路径和符号。
模型是否检索、检索哪个分区由工具决策和系统提示控制；引用仍需要结合原文审阅。
正文超过长度限制会标记截断。相似度分数不代表正确率。

会话只保存在当前进程内，按完整对话轮次淘汰，保留工具调用 ID、结果及模型返回的推理元数据。
失败的模型请求不会提交到会话历史；工具错误会反馈给模型，便于修正检索或说明限制。
每个响应最多执行 4 个工具调用；达到调用轮数上限后，再请求一次禁止工具的最终回答。
大段输入和较多检索结果仍可能触及模型上下文上限，可用 `/clear` 或减小历史、结果数量及正文长度。
用户问题发送至 DeepSeek；检索问题发送至 embedding 服务；命中的知识库片段会发送至 DeepSeek 生成回答。

## 4. 验证

```sh
cargo test -p chat_agent
cargo clippy -p chat_agent --all-targets -- -D warnings
```

测试使用本地模拟 Chat API，无需真实 key、DeepSeek 计费、Qdrant 或 embedding 服务；覆盖工具协议、推理元数据回放、完整会话裁剪、失败回滚、配置和向量校验、来源格式以及命令行参数。

连接失败时先检查 Qdrant 集合是否存在、gRPC 是否使用 6334、embedding `/health` 是否就绪。
向量维度错误时核对模型、集合和 `EMBEDDING_DIMENSION`；请勿用随机或不同模型的向量替代。
