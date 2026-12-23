use std::{
  env,
  time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result};
use debezium_rdkafka_example::{
  event::{Change, User},
  sink::RedisSink,
};
use redis::aio::ConnectionManager;

fn upsert(name: &str) -> Change {
  Change::Upsert(User {
    id: 1,
    name: name.into(),
    email: "order@example.com".into(),
  })
}

async fn read_user(connection: &mut ConnectionManager, key: &str) -> Result<Option<User>> {
  let value: Option<String> = redis::cmd("GET").arg(key).query_async(connection).await?;
  value
    .as_deref()
    .map(serde_json::from_str)
    .transpose()
    .context("decode cached user")
}

#[tokio::test]
#[ignore = "requires Redis; run cargo test --test redis_sink -- --ignored"]
async fn crud_replays_and_concurrent_stale_writes_preserve_order() -> Result<()> {
  let url = env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:16379/".into());
  let client = redis::Client::open(url)?;
  let mut connection = ConnectionManager::new(client).await?;
  let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
  let prefix = format!("cdc-sink-test:{}:{timestamp}:", std::process::id());
  let key = format!("{prefix}1");
  let checkpoint = format!("{prefix}__cdc:test:0");
  let mut sink = RedisSink::new(connection.clone(), prefix.clone(), "test");

  let result: Result<()> = async {
    assert!(sink.apply(&upsert("created"), 10).await?);
    assert_eq!(
      read_user(&mut connection, &key)
        .await?
        .context("created user missing")?
        .name,
      "created"
    );
    assert!(sink.apply(&upsert("updated"), 11).await?);
    assert!(!sink.apply(&upsert("created"), 10).await?);
    assert_eq!(
      read_user(&mut connection, &key)
        .await?
        .context("updated user missing")?
        .name,
      "updated"
    );
    assert!(sink.apply(&Change::Delete(1), 12).await?);
    assert!(!sink.apply(&upsert("updated"), 11).await?);
    assert!(read_user(&mut connection, &key).await?.is_none());
    assert!(sink.apply(&Change::Tombstone, 13).await?);
    assert!(sink.apply(&upsert("recreated"), 14).await?);
    assert!(!sink.apply(&Change::Tombstone, 13).await?);
    assert!(!sink.apply(&Change::Delete(1), 12).await?);
    assert_eq!(
      read_user(&mut connection, &key)
        .await?
        .context("recreated user missing")?
        .name,
      "recreated"
    );

    let mut restarted = RedisSink::new(connection.clone(), prefix, "test");
    assert!(!restarted.apply(&upsert("old after restart"), 11).await?);
    let newer = upsert("newer");
    let older = upsert("older");
    let (new_result, old_result) =
      tokio::join!(sink.apply(&newer, 20), restarted.apply(&older, 19));
    assert!(new_result?);
    old_result?;
    assert_eq!(
      read_user(&mut connection, &key)
        .await?
        .context("concurrent user missing")?
        .name,
      "newer"
    );

    let large_offset = 9_007_199_254_740_992;
    assert!(sink.apply(&upsert("large offset"), large_offset).await?);
    assert!(
      sink
        .apply(&upsert("adjacent large offset"), large_offset + 1)
        .await?
    );
    assert!(!sink.apply(&Change::Delete(1), large_offset).await?);
    assert!(!sink.apply(&upsert("same offset"), large_offset + 1).await?);
    assert_eq!(
      read_user(&mut connection, &key)
        .await?
        .context("large offset user missing")?
        .name,
      "adjacent large offset"
    );
    assert!(sink.apply(&Change::Delete(1), -1).await.is_err());
    let stored: String = redis::cmd("GET")
      .arg(&checkpoint)
      .query_async(&mut connection)
      .await?;
    assert_eq!(stored, format!("{:020}", large_offset + 1));
    Ok(())
  }
  .await;

  let cleanup: redis::RedisResult<usize> = redis::cmd("DEL")
    .arg(&key)
    .arg(&checkpoint)
    .query_async(&mut connection)
    .await;
  result?;
  cleanup.context("clean up Redis integration test")?;
  Ok(())
}
