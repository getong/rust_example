use std::{env, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use rdkafka::{
  Message, Offset, TopicPartitionList,
  config::ClientConfig,
  consumer::{CommitMode, Consumer, StreamConsumer},
};
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

mod event;

use event::Change;

struct Config {
  brokers: String,
  topic: String,
  group: String,
  redis_url: String,
  key_prefix: String,
}

impl Config {
  fn from_env() -> Self {
    Self {
      brokers: env::var("KAFKA_BROKERS").unwrap_or_else(|_| "127.0.0.1:19092".into()),
      topic: env::var("KAFKA_TOPIC").unwrap_or_else(|_| "cdc.public.users".into()),
      group: env::var("KAFKA_GROUP_ID").unwrap_or_else(|_| "users-redis-cache".into()),
      redis_url: env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:16379/".into()),
      key_prefix: env::var("REDIS_KEY_PREFIX").unwrap_or_else(|_| "user:".into()),
    }
  }
}

async fn apply_change(
  connection: &mut ConnectionManager,
  change: &Change,
  prefix: &str,
) -> Result<()> {
  let command = match change {
    Change::Upsert(user) => {
      let mut command = redis::cmd("SET");
      command
        .arg(format!("{prefix}{}", user.id))
        .arg(serde_json::to_string(user).context("serialize user")?);
      command
    }
    Change::Delete(id) => {
      let mut command = redis::cmd("DEL");
      command.arg(format!("{prefix}{id}"));
      command
    }
    Change::Tombstone => return Ok(()),
  };

  for attempt in 1 ..= 5 {
    match command.query_async::<()>(connection).await {
      Ok(()) => return Ok(()),
      Err(error) if attempt < 5 => {
        warn!(attempt, %error, "Redis write failed; retrying current event");
        tokio::time::sleep(Duration::from_secs(1)).await;
      }
      Err(error) => return Err(error).context("Redis write failed after 5 attempts"),
    }
  }
  bail!("Redis retry loop ended unexpectedly")
}

#[tokio::main]
async fn main() -> Result<()> {
  tracing_subscriber::fmt()
    .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
    .with_target(false)
    .init();

  let config = Config::from_env();
  let consumer: Arc<StreamConsumer> = Arc::new(
    ClientConfig::new()
      .set("bootstrap.servers", &config.brokers)
      .set("group.id", &config.group)
      .set("auto.offset.reset", "earliest")
      .set("enable.auto.commit", "false")
      .set("enable.auto.offset.store", "false")
      .set("max.poll.interval.ms", "300000")
      .set("session.timeout.ms", "10000")
      .set("socket.timeout.ms", "10000")
      .create()
      .context("create Kafka consumer")?,
  );
  consumer
    .subscribe(&[&config.topic])
    .context("subscribe to CDC topic")?;

  let redis_client = redis::Client::open(config.redis_url.as_str()).context("parse REDIS_URL")?;
  let connection_config = ConnectionManagerConfig::new()
    .set_connection_timeout(Some(Duration::from_secs(3)))
    .set_response_timeout(Some(Duration::from_secs(3)))
    .set_number_of_retries(2);
  let mut connection = ConnectionManager::new_with_config(redis_client, connection_config)
    .await
    .context("connect to Redis")?;

  info!(brokers = %config.brokers, topic = %config.topic, group = %config.group, "CDC consumer started");
  let shutdown = tokio::signal::ctrl_c();
  tokio::pin!(shutdown);

  loop {
    let message = tokio::select! {
        result = &mut shutdown => {
            result.context("listen for shutdown signal")?;
            info!("CDC consumer stopped");
            break;
        }
        result = consumer.recv() => result.context("receive Kafka message")?.detach(),
    };

    let change = event::decode(message.payload(), message.key()).with_context(|| {
      format!(
        "decode event at {}[{}] offset {}",
        message.topic(),
        message.partition(),
        message.offset()
      )
    })?;
    apply_change(&mut connection, &change, &config.key_prefix).await?;

    info!(
      topic = message.topic(),
      partition = message.partition(),
      offset = message.offset(),
      operation = change.operation(),
      "Applied CDC event"
    );

    let mut offsets = TopicPartitionList::new();
    offsets.add_partition_offset(
      message.topic(),
      message.partition(),
      Offset::Offset(message.offset() + 1),
    )?;
    let commit_consumer = Arc::clone(&consumer);
    tokio::task::spawn_blocking(move || commit_consumer.commit(&offsets, CommitMode::Sync))
      .await
      .context("join Kafka commit task")?
      .context("commit Kafka offset after Redis write")?;
  }
  Ok(())
}
