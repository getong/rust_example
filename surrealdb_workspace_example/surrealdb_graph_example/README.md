# SurrealDB 九层复杂关系示例

示例包含 18 个人物、2 家公司、2 座城市，使用 36 条 `follows`、7 条 `works_at` 和 2 条 `located_in` 关系构造分支、交叉、汇合及环路。层数按经过的边数计算：9 跳对应一条包含 10 个节点的路径。

## 运行

在工作区根目录启动已有的本地 SurrealDB 容器，再运行示例：

```sh
./start_surrealdb.sh
cargo run -p surrealdb_graph_example
```

程序连接 `127.0.0.1:9000`，使用 `root/root`，选择 `graph_examples/graph_demo`。Rust 入口直接加载 `schema.surql` 和 `seed.surql`，运行时与独立 SQL 文件使用同一份数据。每次运行会在事务中清空该示例数据库的三张关系表并重建固定 ID 的边，人物、公司和城市使用 `UPSERT`，因此可重复运行；请使用专用的示例数据库。

程序会自动创建所需的命名空间和数据库。连接其他端口时，可设置 `SURREALDB_ENDPOINT`，例如 `SURREALDB_ENDPOINT=127.0.0.1:19000 cargo run -p surrealdb_graph_example`。

## 九层网络

| 距离 Alice 的最少跳数 | 主链 | 分支 |
| --- | --- | --- |
| 0 | Alice | — |
| 1 | Bob | Blake |
| 2 | Carol | Casey |
| 3 | Dave | Drew |
| 4 | Erin | Ellis |
| 5 | Frank | Flynn |
| 6 | Grace | Greta |
| 7 | Heidi | Harper |
| 8 | Ivan | Iris |
| 9 | Judy | 汇合到 Judy |

主链为：

```text
Alice → Bob → Carol → Dave → Erin → Frank → Grace → Heidi → Ivan → Judy
```

另一条完整分支为 `Alice → Blake → Casey → Drew → Ellis → Flynn → Greta → Harper → Iris → Judy`。相邻层的两个节点之间还有交叉连接，例如 `Bob → Casey`、`Casey → Dave`、`Grace → Harper`、`Harper → Ivan`，因此 Alice 到 Judy 一共有 256 条九跳最短路径。

回边 `Erin → Bob`、`Grace → Carol`、`Ivan → Frank` 以及 `Judy → Alice` 形成多个环。这些边只向前面的层回退，不会缩短 Alice 到 Judy 的距离。`relationship` 包含 `friend`、`colleague`、`mentor`，`since` 表示建立关系的年份，可用于逐边筛选。

Heidi 就职于 Orbit，Harper 就职于 Acme，两家公司分别位于 Shanghai 和 Beijing。沿七跳关注、再经过 `works_at` 和 `located_in`，就是跨人物、公司和城市的九跳混合关系。

## 查询与输出

程序打印人物和关注边，逐层查询 Alice 恰好 1–9 跳可达的人物，再执行边属性筛选、混合关系、无环递归、最短路径及九跳反向查询，最后统计所有人物的直接出边数量。

| 文件 | 用途 |
| --- | --- |
| `queries/01_one_hop.surql`、`02_reverse.surql` | 一跳正向、反向查询 |
| `queries/03_two_hops.surql`、`04_three_hops.surql` | 基础两跳、三跳查询 |
| `queries/05_recommendations.surql` | 排除自身和直接好友的两跳推荐 |
| `queries/06_edge_filter.surql` | 九条边均满足年份、关系类型条件 |
| `queries/07_mixed_relations.surql` | 七跳关注 + 公司 + 城市，共九跳 |
| `queries/08_recursive.surql` | 1–9 跳内无环可达的人物，终点去重 |
| `queries/09_shortest_path.surql` | 九跳上限内的一条最短路径 |
| `queries/10_all_shortest_paths.surql` | 九跳上限内的全部最短路径 |
| `queries/11_nine_hops.surql` | 显式展开九跳正向关系 |
| `queries/12_reverse_nine_hops.surql` | 从目标反向查询九跳关系 |

独立执行查询时绑定 `$start = person:alice`、`$target = person:judy`；边筛选还需 `$min_year = 2020`、`$relationship = 'friend'`。Rust 入口已经绑定这些参数。

```sql
RETURN array::sort(array::distinct(
    $start
        ->follows->person->follows->person->follows->person
        ->follows->person->follows->person->follows->person
        ->follows->person->follows->person->follows->person.name
));
```

显式九跳查询允许重复经过节点，`array::distinct` 只对终点去重，因此结果也可能包含沿环路九跳到达的人物；这与“距离 Alice 最少九跳”的含义不同。递归和最短路径示例使用 `acyclic` 排除单条路径内的重复节点。默认筛选条件下，九跳好友查询仅返回 Judy；九跳混合查询返回 Beijing 和 Shanghai。
