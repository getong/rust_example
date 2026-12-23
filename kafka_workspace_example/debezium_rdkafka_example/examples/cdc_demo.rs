use std::{
  env,
  time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, ensure};
use redis::aio::MultiplexedConnection;
use serde_json::{Value, json};
use tokio_postgres::{Client, NoTls};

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
  postgres: &Client,
  redis: &mut MultiplexedConnection,
  id: i64,
  email: &str,
  key: &str,
  wait_timeout: Duration,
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
  wait_for_cache(
    redis,
    key,
    Some(json!({"id": id, "name": "Rust CDC Updated", "email": updated_email})),
    "UPDATE",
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
  wait_for_cache(redis, key, None, "DELETE", wait_timeout).await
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
  let (postgres, connection) = postgres_config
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
  println!("Created demo user id={id}; observing Redis key {key}");

  let result = verify_changes(&postgres, &mut redis, id, &email, &key, wait_timeout).await;
  if result.is_err()
    && let Err(error) = postgres
      .execute("DELETE FROM public.users WHERE id = $1", &[&id])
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
  println!("CDC demo passed: PostgreSQL INSERT / UPDATE / DELETE reached Redis.");
  Ok(())
}
