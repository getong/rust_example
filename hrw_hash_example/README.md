# HRW 哈希与动态增删节点

运行演示，也可以传入要查询的 key：

```sh
cargo run
cargo run -- order:20261229
```

程序从 `node-a`、`node-b`、`node-c` 开始，新增 `node-d`，再移除 `node-b`，最后展示空节点集合。每个阶段都会显示指定 key 的哈希值、节点优先级和归属节点；增删节点时还会显示 10,000 条 key 的节点分布、迁移数量和前 8 条迁移示例，并通过断言验证迁移规则。

## 如何找到 key 对应的节点

```rust
use hrw_hash::HrwNodes;

let nodes = HrwNodes::new(["node-a", "node-b", "node-c"]);
let key = "user:1001";
let owner = nodes.sorted(&key).next().copied();
let replicas: Vec<_> = nodes.sorted(&key).take(2).copied().collect();
```

`sorted(&key)` 按 HRW 得分从高到低排列节点，首个节点就是归属节点，后续节点可以作为副本候选。节点集合为空时，`next()` 返回 `None`。实际写入副本、搬迁数据和故障检测需要业务层实现。

输出中的 `key hash` 是 key 自身的哈希，帮助观察同一个 key 在增删节点时哈希不变。HRW 会结合 key 和每个节点的哈希计算得分，再选择得分最高的节点；不能仅凭 key 的哈希值对节点数取模来确定归属。程序直接调用库的 `sorted` 方法完成选择。

## 动态增删节点

`hrw-hash 2.0.3` 没有公开的增删节点方法，因此先修改节点 ID 列表，再用 `HrwNodes::new` 重建路由表。重建只计算路由，不会自动搬迁数据。

- 新增节点时，发生迁移的 key 只会转移到新增节点，其余 key 保持原归属。
- 移除节点时，只有原本属于被移除节点的 key 会重新分配。
- 本例各节点权重相同，从 3 个增加到 4 个节点时，预期约四分之一的 key 会迁移；从 4 个移除 1 个节点时，同样预期约四分之一迁移。实际比例由 key 样本决定。

各客户端需要使用相同的节点 ID、节点集合、权重、key 表示和哈希配置，才能得到一致的归属。成员变更时还需要协调路由版本和已有数据的迁移；本例只演示映射变化。
