# SurrealDB Graph 示例

这个项目演示 SurrealDB 的图数据模型：

- `person` 是节点表，保存人。
- `follows` 是关系表，使用 `TYPE RELATION IN person OUT person` 表示有方向的边。
- `RELATE person:alice->follows->person:bob` 创建一条 Alice 指向 Bob 的边。
- `->follows->person` 沿出边查找下一层，`<-follows<-person` 沿入边查找上一层。

## 运行

先在工作区根目录启动已有的本地 SurrealDB 容器：

```sh
./start_surrealdb.sh
cargo run -p surrealdb_graph_example
```

示例连接 `127.0.0.1:9000`，使用 `root/root`，并选择 `graph_examples/graph_demo`。
示例使用固定的记录 ID，并通过 `DEFINE ... IF NOT EXISTS` 和 `UPSERT` 处理已有表和节点；关系数据会在每次运行时重建，因此可以重复执行。

## 多层关系查询

查询 Alice 的一层出边邻居：

```sql
SELECT ->follows->person.{ id, name } AS neighbors
FROM person:alice;
```

查询 Alice 的两层关系：

```sql
SELECT ->follows->person->follows->person.{ id, name } AS neighbors
FROM person:alice;
```

查询三层关系只需要继续追加一段 `->follows->person`：

```sql
SELECT ->follows->person->follows->person->follows->person.{ id, name } AS neighbors
FROM person:alice;
```

反向查询谁指向 Erin：

```sql
SELECT <-follows<-person.{ id, name } AS followers
FROM person:erin;
```

图查询可能返回重复节点。例如 Alice 到 Erin 既可以直接到达，也可能通过 Bob 到达。如果业务需要去重，可以在结果上使用 `array::distinct(...)`，或者把路径和节点一起查询后在应用层保留路径信息。
