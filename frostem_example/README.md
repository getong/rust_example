# frostem 使用演示

`frostem` 提供预生成的 Snowball 词干提取算法，用于把单词的不同形式转换为可比较的词干。适合用于全文搜索的文本归一化，以及文本统计中的词形合并。使用时不需要安装 Snowball 编译器。

## 运行

```bash
cargo run --locked
```

示例使用 `Cargo.toml` 中的 `frostem = "3.20261220.0"`，并通过 `Cargo.lock` 锁定版本。

## 演示内容

1. **英语词干提取**：观察 `run / runs / running` 和 `connected / connecting / connections` 的归一化结果，同时观察 `runner` 的区别。
2. **多语言算法**：通过 `Stemmer::try_from_name("en")` 等语言别名选择英语、德语、法语和西班牙语算法。`Algorithm::all()` 可列出本次构建启用的算法。
3. **搜索效果对比**：查询 `running`，原始词匹配命中 1 篇文档；对文档和查询都提取词干后，命中包含 `run`、`running`、`runs` 的 3 篇文档。

核心接口：

```rust
use frostem::{Algorithm, Stemmer};

let stemmer = Stemmer::new(Algorithm::English);
assert_eq!(stemmer.stem("running"), "run");
assert_eq!(stemmer.stem("connections"), "connect");
```

## 使用边界

- 先按语言需求做预处理；本例先转小写，`frostem` 不会自动转换大小写。
- 每次 `stem()` 处理一个词。示例自行按非字母字符切分文本，仅用于演示；生产环境需要适合目标语言的分词器。
- 词干提取依据规则裁剪词形，不等于词形还原或语义理解。词干可能不是完整单词，也不能保证同义词得到相同结果，例如 `runner` 不会归一化为 `run`。
- 文档与查询必须采用相同的预处理和词干算法。本例扫描小型文档数组；真实搜索系统通常在建索引和查询两个阶段分别执行同样的归一化。
- 默认启用全部算法。只需要部分语言时，可设置 `default-features = false` 并选择 `features = ["english", "german"]`；本例还用到了法语和西班牙语，需一并启用。
