use std::{
  env,
  time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use debezium_rdkafka_example::event::{self, Change, User};
use rdkafka::{
  Message, Offset, TopicPartitionList,
  config::ClientConfig,
  consumer::{BaseConsumer, Consumer},
};
use redis::aio::MultiplexedConnection;
use serde_json::{Value, json};
use tokio_postgres::{Client, NoTls};

fn upsert(id: i64, name: &str, email: &str) -> Change {
  Change::Upsert(User {
    id,
    name: name.into(),
    email: email.into(),
  })
}

struct Audit {
  consumer: BaseConsumer,
  expected: Vec<Change>,
  ids: Vec<i64>,
}

impl Audit {
  fn start() -> Result<Self> {
    let brokers = env::var("KAFKA_BROKERS").unwrap_or_else(|_| "127.0.0.1:19092".into());
    let topic = env::var("KAFKA_TOPIC").unwrap_or_else(|_| "cdc.public.users".into());
    let consumer: BaseConsumer = ClientConfig::new()
      .set("bootstrap.servers", brokers)
      .set(
        "group.id",
        format!("cdc-order-audit-{}", std::process::id()),
      )
      .set("enable.auto.commit", "false")
      .set("enable.auto.offset.store", "false")
      .set("allow.auto.create.topics", "false")
      .create()
      .context("create Kafka order audit consumer")?;
    let (_, high) = consumer
      .fetch_watermarks(&topic, 0, Duration::from_secs(10))
      .context("read Kafka audit starting offset")?;
    let mut assignment = TopicPartitionList::new();
    assignment.add_partition_offset(&topic, 0, Offset::Offset(high))?;
    consumer
      .assign(&assignment)
      .context("assign Kafka order audit consumer")?;
    Ok(Self {
      consumer,
      expected: Vec::new(),
      ids: Vec::new(),
    })
  }

  fn expect(&mut self, change: Change) {
    let id = match &change {
      Change::Upsert(user) => user.id,
      Change::Delete(id) => *id,
      Change::Tombstone => return,
    };
    if !self.ids.contains(&id) {
      self.ids.push(id);
    }
    self.expected.push(change);
  }

  fn verify(self) -> Result<()> {
    let started = Instant::now();
    let mut observed = Vec::new();
    while observed.len() < self.expected.len() && started.elapsed() < Duration::from_secs(30) {
      let Some(message) = self.consumer.poll(Duration::from_millis(100)) else {
        continue;
      };
      let message = message.context("read Kafka audit event")?;
      let change = event::decode(message.payload(), message.key())?;
      let id = match &change {
        Change::Upsert(user) => user.id,
        Change::Delete(id) => *id,
        Change::Tombstone => continue,
      };
      if self.ids.contains(&id) {
        observed.push(change);
      }
    }
    ensure!(
      observed == self.expected,
      "Kafka event order differs from PostgreSQL writes: expected {:?}, observed {observed:?}",
      self.expected
    );
    println!(
      "PASS ORDER: all {} row events match PostgreSQL write order",
      observed.len()
    );
    Ok(())
  }
}

async fn wait_for_cache(
  connection: &mut MultiplexedConnection,
  key: &str,
  expected: Option<Value>,
  stage: &str,
  wait_timeout: Duration,
) -> Result<()> {
  let mut observed = None;
  tokio::time::timeout(wait_timeout, async {
    loop {
      let value: Option<String> = redis::cmd("GET")
        .arg(key)
        .query_async(connection)
        .await
        .context("read user cache from Redis")?;
      observed = value
        .as_deref()
        .map(serde_json::from_str::<Value>)
        .transpose()
        .context("decode cached user JSON")?;
      if observed == expected {
        return Ok::<(), anyhow::Error>(());
      }
      tokio::time::sleep(Duration::from_millis(200)).await;
    }
  })
  .await
  .with_context(|| {
    format!("{stage} timed out for {key}: expected {expected:?}, last observed {observed:?}")
  })??;
  println!(
    "PASS {stage}: {key} => {}",
    observed.map_or_else(|| "(deleted)".into(), |value| value.to_string())
  );
  Ok(())
}

async fn verify_changes(
  postgres: &mut Client,
  redis: &mut MultiplexedConnection,
  id: i64,
  email: &str,
  key: &str,
  wait_timeout: Duration,
  audit: &mut Audit,
) -> Result<()> {
  wait_for_cache(
    redis,
    key,
    Some(json!({"id": id, "name": "Rust CDC Demo", "email": email})),
    "INSERT",
    wait_timeout,
  )
  .await?;

  let updated_email = format!("updated-{email}");
  let affected = postgres
    .execute(
      "UPDATE public.users SET name = $1, email = $2 WHERE id = $3",
      &[&"Rust CDC Updated", &updated_email, &id],
    )
    .await
    .context("update demo user")?;
  ensure!(
    affected == 1,
    "expected to update one demo user, updated {affected}"
  );
  audit.expect(upsert(id, "Rust CDC Updated", &updated_email));
  wait_for_cache(
    redis,
    key,
    Some(json!({"id": id, "name": "Rust CDC Updated", "email": updated_email})),
    "UPDATE",
    wait_timeout,
  )
  .await?;

  let row = postgres
    .query_one(
      "SELECT id, name, email FROM public.users WHERE id = $1",
      &[&id],
    )
    .await?;
  let selected_id: i64 = row.try_get("id")?;
  let selected_name: String = row.try_get("name")?;
  let selected_email: String = row.try_get("email")?;
  wait_for_cache(
    redis,
    key,
    Some(json!({"id": selected_id, "name": selected_name, "email": selected_email})),
    "READ (PostgreSQL SELECT / Redis GET)",
    wait_timeout,
  )
  .await?;

  let transaction = postgres
    .transaction()
    .await
    .context("begin ordered update transaction")?;
  for sequence in 1 ..= 32 {
    let name = format!("Ordered update {sequence:02}");
    let affected = transaction
      .execute(
        "UPDATE public.users SET name = $1 WHERE id = $2",
        &[&name, &id],
      )
      .await?;
    ensure!(affected == 1, "ordered update affected {affected} rows");
    audit.expect(upsert(id, &name, &updated_email));
  }
  transaction
    .commit()
    .await
    .context("commit ordered update transaction")?;
  wait_for_cache(
    redis,
    key,
    Some(json!({"id": id, "name": "Ordered update 32", "email": updated_email})),
    "32 UPDATES IN ONE TRANSACTION",
    wait_timeout,
  )
  .await?;

  let affected = postgres
    .execute("DELETE FROM public.users WHERE id = $1", &[&id])
    .await
    .context("delete demo user")?;
  ensure!(
    affected == 1,
    "expected to delete one demo user, deleted {affected}"
  );
  audit.expect(Change::Delete(id));
  wait_for_cache(redis, key, None, "DELETE", wait_timeout).await?;

  postgres
    .execute(
      "INSERT INTO public.users (id, name, email) VALUES ($1, $2, $3)",
      &[&id, &"Recreated user", &updated_email],
    )
    .await?;
  audit.expect(upsert(id, "Recreated user", &updated_email));
  wait_for_cache(
    redis,
    key,
    Some(json!({"id": id, "name": "Recreated user", "email": updated_email})),
    "REINSERT SAME PRIMARY KEY",
    wait_timeout,
  )
  .await?;

  let moved = postgres
    .query_one(
      "UPDATE public.users SET id = DEFAULT WHERE id = $1 RETURNING id",
      &[&id],
    )
    .await?;
  let moved_id: i64 = moved.try_get("id")?;
  let prefix = env::var("REDIS_KEY_PREFIX").unwrap_or_else(|_| "user:".into());
  let moved_key = format!("{prefix}{moved_id}");
  audit.expect(Change::Delete(id));
  audit.expect(upsert(moved_id, "Recreated user", &updated_email));
  wait_for_cache(
    redis,
    key,
    None,
    "PRIMARY KEY UPDATE: OLD KEY DELETED",
    wait_timeout,
  )
  .await?;
  wait_for_cache(
    redis,
    &moved_key,
    Some(json!({"id": moved_id, "name": "Recreated user", "email": updated_email})),
    "PRIMARY KEY UPDATE: NEW KEY CREATED",
    wait_timeout,
  )
  .await?;

  postgres
    .execute("DELETE FROM public.users WHERE id = $1", &[&moved_id])
    .await?;
  audit.expect(Change::Delete(moved_id));
  wait_for_cache(redis, &moved_key, None, "FINAL DELETE", wait_timeout).await
}

#[tokio::main]
async fn main() -> Result<()> {
  let postgres_url = env::var("POSTGRES_URL")
    .unwrap_or_else(|_| "postgres://postgres:postgres@127.0.0.1:15432/app".into());
  let redis_url = env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:16379/".into());
  let prefix = env::var("REDIS_KEY_PREFIX").unwrap_or_else(|_| "user:".into());
  let timeout_seconds: u64 = env::var("CDC_WAIT_TIMEOUT_SECS")
    .unwrap_or_else(|_| "30".into())
    .parse()
    .context("parse CDC_WAIT_TIMEOUT_SECS")?;
  ensure!(
    timeout_seconds > 0,
    "CDC_WAIT_TIMEOUT_SECS must be positive"
  );
  let wait_timeout = Duration::from_secs(timeout_seconds);

  let mut postgres_config: tokio_postgres::Config =
    postgres_url.parse().context("parse POSTGRES_URL")?;
  postgres_config.connect_timeout(Duration::from_secs(5));
  let (mut postgres, connection) = postgres_config
    .connect(NoTls)
    .await
    .context("connect to PostgreSQL; run bash scripts/up.sh first")?;
  let connection_task = tokio::spawn(connection);

  let redis_client = redis::Client::open(redis_url).context("parse REDIS_URL")?;
  let mut redis = tokio::time::timeout(
    Duration::from_secs(5),
    redis_client.get_multiplexed_async_connection(),
  )
  .await
  .context("Redis connection timed out")?
  .context("connect to Redis")?;
  let mut audit = tokio::task::spawn_blocking(Audit::start)
    .await
    .context("join Kafka audit setup")??;

  let timestamp = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .context("read system clock")?
    .as_nanos();
  let email = format!("cdc-demo-{}-{timestamp}@example.com", std::process::id());
  let row = postgres
    .query_one(
      "INSERT INTO public.users (name, email) VALUES ($1, $2) RETURNING id",
      &[&"Rust CDC Demo", &email],
    )
    .await
    .context("insert demo user")?;
  let id: i64 = row.try_get("id").context("read generated user id")?;
  let key = format!("{prefix}{id}");
  audit.expect(upsert(id, "Rust CDC Demo", &email));
  println!("Created demo user id={id}; observing Redis key {key}");

  let result = verify_changes(
    &mut postgres,
    &mut redis,
    id,
    &email,
    &key,
    wait_timeout,
    &mut audit,
  )
  .await;
  let updated_email = format!("updated-{email}");
  if result.is_err()
    && let Err(error) = postgres
      .execute(
        "DELETE FROM public.users WHERE id = $1 OR email = $2 OR email = $3",
        &[&id, &email, &updated_email],
      )
      .await
  {
    eprintln!("Failed to clean up demo user id={id}: {error}");
  }
  drop(postgres);
  connection_task
    .await
    .context("join PostgreSQL connection task")?
    .context("PostgreSQL connection failed")?;
  result?;
  tokio::task::spawn_blocking(move || audit.verify())
    .await
    .context("join Kafka order audit")??;
  println!(
    "CDC demo passed: CRUD, rapid updates, primary key changes and Kafka event order verified."
  );
  Ok(())
}
