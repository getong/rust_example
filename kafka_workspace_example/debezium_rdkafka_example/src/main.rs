use std::{env, sync::Arc, time::Duration};

use anyhow::{Context, Result, ensure};
use debezium_rdkafka_example::{event, ordering, sink::RedisSink};
use rdkafka::{
  Message, Offset, TopicPartitionList,
  config::ClientConfig,
  consumer::{CommitMode, Consumer, StreamConsumer},
};
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use tracing::info;
use tracing_subscriber::EnvFilter;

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
      .set("allow.auto.create.topics", "false")
      .set("max.poll.interval.ms", "300000")
      .set("session.timeout.ms", "10000")
      .set("socket.timeout.ms", "10000")
      .create()
      .context("create Kafka consumer")?,
  );
  let metadata_consumer = Arc::clone(&consumer);
  let metadata_topic = config.topic.clone();
  tokio::task::spawn_blocking(move || {
    ordering::validate_topic(&metadata_consumer, &metadata_topic)
  })
  .await
  .context("join Kafka metadata task")?
  .context("validate single-partition CDC ordering")?;
  consumer
    .subscribe(&[&config.topic])
    .context("subscribe to CDC topic")?;

  let redis_client = redis::Client::open(config.redis_url.as_str()).context("parse REDIS_URL")?;
  let connection_config = ConnectionManagerConfig::new()
    .set_connection_timeout(Some(Duration::from_secs(3)))
    .set_response_timeout(Some(Duration::from_secs(3)))
    .set_number_of_retries(2);
  let connection = ConnectionManager::new_with_config(redis_client, connection_config)
    .await
    .context("connect to Redis")?;
  let mut sink = RedisSink::new(connection, config.key_prefix, &config.topic);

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

    ensure!(
      message.partition() == 0,
      "ordered CDC cannot process partition {}; keep the topic at one partition",
      message.partition()
    );
    let change = event::decode(message.payload(), message.key()).with_context(|| {
      format!(
        "decode event at {}[{}] offset {}",
        message.topic(),
        message.partition(),
        message.offset()
      )
    })?;
    let applied = sink
      .apply(&change, message.offset())
      .await
      .with_context(|| {
        format!(
          "apply CDC event at {}[0] offset {}",
          message.topic(),
          message.offset()
        )
      })?;

    info!(
      topic = message.topic(),
      partition = message.partition(),
      offset = message.offset(),
      operation = change.operation(),
      applied,
      "Processed CDC event"
    );

    let mut offsets = TopicPartitionList::new();
    offsets.add_partition_offset(
      message.topic(),
      message.partition(),
      Offset::Offset(
        message
          .offset()
          .checked_add(1)
          .context("Kafka offset overflow")?,
      ),
    )?;
    let commit_consumer = Arc::clone(&consumer);
    tokio::task::spawn_blocking(move || commit_consumer.commit(&offsets, CommitMode::Sync))
      .await
      .context("join Kafka commit task")?
      .context("commit Kafka offset after Redis write")?;
  }
  Ok(())
}
