use std::time::Duration;

use anyhow::{Context, Result, ensure};
use rdkafka::consumer::{Consumer, StreamConsumer};

fn validate_partitions(partitions: &[i32]) -> Result<()> {
  ensure!(
    partitions == [0],
    "ordered CDC requires exactly one Kafka partition (partition 0), found {partitions:?}"
  );
  Ok(())
}

pub fn validate_topic(consumer: &StreamConsumer, topic: &str) -> Result<()> {
  let metadata = consumer
    .fetch_metadata(Some(topic), Duration::from_secs(10))
    .context("fetch CDC topic metadata")?;
  let topic_metadata = metadata
    .topics()
    .iter()
    .find(|metadata| metadata.name() == topic)
    .context("CDC topic is missing; run scripts/register-connector.sh first")?;
  ensure!(
    topic_metadata.error().is_none(),
    "CDC topic metadata error: {:?}",
    topic_metadata.error()
  );
  let partitions: Vec<_> = topic_metadata
    .partitions()
    .iter()
    .map(|partition| partition.id())
    .collect();
  validate_partitions(&partitions)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn global_order_requires_the_single_partition_zero() -> Result<()> {
    validate_partitions(&[0])?;
    for partitions in [&[][..], &[0, 1], &[1]] {
      assert!(validate_partitions(partitions).is_err());
    }
    Ok(())
  }
}
