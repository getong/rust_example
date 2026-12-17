use serde::Deserialize;
use surrealdb::{
  Surreal,
  engine::remote::ws::{Client, Ws},
  opt::auth::Root,
  types::{RecordId, SurrealValue, ToSql, Value},
};

const MAX_HOPS: usize = 9;

#[derive(Deserialize, SurrealValue)]
struct Person {
  id: RecordId,
  name: String,
}

#[derive(Deserialize, SurrealValue)]
struct Connection {
  in_: RecordId,
  out: RecordId,
  relationship: String,
  since: i64,
}

#[derive(Deserialize, SurrealValue)]
struct OutgoingCount {
  name: String,
  outgoing_count: i64,
}

#[tokio::main]
async fn main() -> surrealdb::Result<()> {
  let db: Surreal<Client> = Surreal::init();
  let endpoint = std::env::var("SURREALDB_ENDPOINT").unwrap_or_else(|_| "127.0.0.1:9000".into());
  db.connect::<Ws>(endpoint).await?;
  db.signin(Root {
    username: "root".into(),
    password: "root".into(),
  })
  .await?;
  db.query("DEFINE NAMESPACE IF NOT EXISTS graph_examples")
    .await?
    .check()?;
  db.use_ns("graph_examples").await?;
  db.query("DEFINE DATABASE IF NOT EXISTS graph_demo")
    .await?
    .check()?;
  db.use_db("graph_demo").await?;

  db.query(include_str!("../schema.surql")).await?.check()?;
  db.query(include_str!("../seed.surql")).await?.check()?;
  print_people(&db).await?;
  print_directed_edges(&db).await?;
  print_hop_neighbors(&db).await?;
  print_query_examples(&db).await?;
  print_outgoing_counts(&db).await?;

  Ok(())
}

async fn print_people(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db.query("SELECT id, name FROM person ORDER BY id").await?;
  let people: Vec<Person> = response.take(0)?;
  println!("\n所有人物节点（{} 个）：", people.len());
  for person in people {
    println!("  {}: {}", person.id.to_sql(), person.name);
  }
  Ok(())
}

async fn print_directed_edges(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query("SELECT in AS in_, out, relationship, since FROM follows ORDER BY id")
    .await?;
  let connections: Vec<Connection> = response.take(0)?;
  println!("\n所有关注边（{} 条）：", connections.len());
  for connection in connections {
    println!(
      "  {} -> {}: {}, {}",
      connection.in_.to_sql(),
      connection.out.to_sql(),
      connection.relationship,
      connection.since
    );
  }
  Ok(())
}

async fn print_hop_neighbors(db: &Surreal<Client>) -> surrealdb::Result<()> {
  for hops in 1 ..= MAX_HOPS {
    let traversal = "->follows->person".repeat(hops);
    let query = format!("RETURN array::sort(array::distinct($start{traversal}.name));");
    let mut response = db
      .query(query)
      .bind(("start", RecordId::new("person", "alice")))
      .await?
      .check()?;
    let neighbors: Vec<String> = response.take(0)?;
    println!("\nAlice 恰好 {hops} 跳可达的人物（终点去重，允许路径中出现环）：{neighbors:?}");
  }
  Ok(())
}

async fn print_query_examples(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let examples = [
    ("一层反向关注", include_str!("../queries/02_reverse.surql")),
    (
      "两层好友推荐",
      include_str!("../queries/05_recommendations.surql"),
    ),
    (
      "九跳好友关系，每条边自 2020 年起",
      include_str!("../queries/06_edge_filter.surql"),
    ),
    (
      "九跳混合关系：七跳关注 + 公司 + 城市",
      include_str!("../queries/07_mixed_relations.surql"),
    ),
    (
      "九跳内无环可达的人物",
      include_str!("../queries/08_recursive.surql"),
    ),
    (
      "Alice 到 Judy 的最短路径（九跳、十个节点）",
      include_str!("../queries/09_shortest_path.surql"),
    ),
    (
      "Alice 到 Judy 的全部最短路径",
      include_str!("../queries/10_all_shortest_paths.surql"),
    ),
    (
      "九跳显式正向遍历",
      include_str!("../queries/11_nine_hops.surql"),
    ),
    (
      "从 Judy 反向遍历九跳",
      include_str!("../queries/12_reverse_nine_hops.surql"),
    ),
  ];

  for (label, query) in examples {
    let mut response = db
      .query(query)
      .bind(("start", RecordId::new("person", "alice")))
      .bind(("target", RecordId::new("person", "judy")))
      .bind(("min_year", 2020_i64))
      .bind(("relationship", "friend"))
      .await?
      .check()?;
    let result: Value = response.take(0)?;
    println!("\n{label}：{}", result.to_sql());
  }
  Ok(())
}

async fn print_outgoing_counts(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query("SELECT name, count(->follows->person) AS outgoing_count FROM person ORDER BY name")
    .await?;
  let counts: Vec<OutgoingCount> = response.take(0)?;
  println!("\n每个人物的直接出边数量：");
  for count in counts {
    println!("  {}: {}", count.name, count.outgoing_count);
  }
  Ok(())
}
