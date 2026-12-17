use serde::Deserialize;
use surrealdb::{
  Surreal,
  engine::remote::ws::{Client, Ws},
  opt::auth::Root,
  types::{RecordId, SurrealValue},
};

#[derive(Debug, Deserialize, SurrealValue)]
struct Person {
  id: RecordId,
  name: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct Connection {
  id: RecordId,
  in_: RecordId,
  out: RecordId,
  relationship: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PathNode {
  id: RecordId,
  name: String,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct PathResult {
  neighbors: Vec<PathNode>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct FollowerResult {
  followers: Vec<PathNode>,
}

#[derive(Debug, Deserialize, SurrealValue)]
struct OutgoingCount {
  id: RecordId,
  name: String,
  outgoing_count: i64,
}

#[tokio::main]
async fn main() -> surrealdb::Result<()> {
  let db: Surreal<Client> = Surreal::init();
  db.connect::<Ws>("127.0.0.1:9000").await?;
  db.signin(Root {
    username: "root".into(),
    password: "root".into(),
  })
  .await?;
  db.use_ns("graph_examples").use_db("graph_demo").await?;

  define_schema(&db).await?;
  seed_graph(&db).await?;
  print_people(&db).await?;
  print_directed_edges(&db).await?;
  print_outgoing_neighbors(&db).await?;
  print_incoming_neighbors(&db).await?;
  print_two_hop_neighbors(&db).await?;
  print_three_hop_paths(&db).await?;
  print_outgoing_counts(&db).await?;

  Ok(())
}

async fn define_schema(db: &Surreal<Client>) -> surrealdb::Result<()> {
  db.query(
    r#"
    DEFINE TABLE IF NOT EXISTS person SCHEMAFULL;
    DEFINE TABLE IF NOT EXISTS follows TYPE RELATION IN person OUT person ENFORCED;
    DEFINE FIELD IF NOT EXISTS name ON person TYPE string;
    DEFINE FIELD IF NOT EXISTS relationship ON follows TYPE string;
    "#,
  )
  .await?
  .check()?;

  Ok(())
}

async fn seed_graph(db: &Surreal<Client>) -> surrealdb::Result<()> {
  db.query(
    r#"
    UPSERT person:alice SET name = 'Alice';
    UPSERT person:bob SET name = 'Bob';
    UPSERT person:carol SET name = 'Carol';
    UPSERT person:dave SET name = 'Dave';
    UPSERT person:erin SET name = 'Erin';

    DELETE follows;
    RELATE person:alice->follows->person:bob SET relationship = 'friend';
    RELATE person:bob->follows->person:carol SET relationship = 'colleague';
    RELATE person:carol->follows->person:dave SET relationship = 'friend';
    RELATE person:bob->follows->person:erin SET relationship = 'friend';
    RELATE person:alice->follows->person:erin SET relationship = 'friend';
    "#,
  )
  .await?
  .check()?;

  Ok(())
}

async fn print_people(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db.query("SELECT id, name FROM person ORDER BY id").await?;
  let people: Vec<Person> = response.take(0)?;
  println!("\n所有节点 person：{people:#?}");
  Ok(())
}

async fn print_directed_edges(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query("SELECT id, in AS in_, out, relationship FROM follows ORDER BY id")
    .await?;
  let connections: Vec<Connection> = response.take(0)?;
  println!("\n所有边 follows：{connections:#?}");
  Ok(())
}

async fn print_outgoing_neighbors(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query("SELECT ->follows->person.{ id, name } AS neighbors FROM person:alice")
    .await?;
  let neighbors: Vec<PathResult> = response.take(0)?;
  println!("\nAlice 的一层出边邻居：{neighbors:#?}");
  Ok(())
}

async fn print_incoming_neighbors(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query("SELECT <-follows<-person.{ id, name } AS followers FROM person:erin")
    .await?;
  let followers: Vec<FollowerResult> = response.take(0)?;
  println!("\n关注 Erin 的一层入边邻居：{followers:#?}");
  Ok(())
}

async fn print_two_hop_neighbors(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query("SELECT ->follows->person->follows->person.{ id, name } AS neighbors FROM person:alice")
    .await?;
  let neighbors: Vec<PathResult> = response.take(0)?;
  println!("\nAlice 的两层关系：{neighbors:#?}");
  Ok(())
}

async fn print_three_hop_paths(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query(
      "SELECT ->follows->person->follows->person->follows->person.{ id, name } AS neighbors FROM \
       person:alice",
    )
    .await?;
  let neighbors: Vec<PathResult> = response.take(0)?;
  println!("\nAlice 的三层关系：{neighbors:#?}");
  Ok(())
}

async fn print_outgoing_counts(db: &Surreal<Client>) -> surrealdb::Result<()> {
  let mut response = db
    .query(
      r#"
      SELECT id, name, count(->follows->person) AS outgoing_count
      FROM person
      WHERE id IN [person:alice, person:bob, person:carol, person:dave, person:erin]
      ORDER BY id
      "#,
    )
    .await?;
  let reachable: Vec<OutgoingCount> = response.take(0)?;
  println!("\n每个节点的直接出边数量（关系数量统计）：{reachable:#?}");
  Ok(())
}
