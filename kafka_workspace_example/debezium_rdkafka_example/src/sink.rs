use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use redis::aio::ConnectionManager;
use tracing::warn;

use crate::event::Change;

pub struct RedisSink {
  connection: ConnectionManager,
  prefix: String,
  checkpoint_key: String,
}

impl RedisSink {
  pub fn new(connection: ConnectionManager, prefix: String, topic: &str) -> Self {
    let checkpoint_key = format!("{prefix}__cdc:{topic}:0");
    Self {
      connection,
      prefix,
      checkpoint_key,
    }
  }

  pub async fn apply(&mut self, change: &Change, offset: i64) -> Result<bool> {
    ensure!(offset >= 0, "Kafka offset must be nonnegative");
    let (key, value) = match change {
      Change::Upsert(user) => (
        format!("{}{}", self.prefix, user.id),
        serde_json::to_string(user).context("serialize user")?,
      ),
      Change::Delete(id) => (format!("{}{id}", self.prefix), String::new()),
      Change::Tombstone => (self.checkpoint_key.clone(), String::new()),
    };
    let mut command = redis::cmd("EVAL");
    command
      .arg(include_str!("apply_change.lua"))
      .arg(2)
      .arg(&self.checkpoint_key)
      .arg(key)
      .arg(format!("{offset:020}"))
      .arg(change.operation())
      .arg(value);

    for attempt in 1 ..= 5 {
      match command.query_async::<i64>(&mut self.connection).await {
        Ok(applied) => return Ok(applied == 1),
        Err(error) if attempt < 5 => {
          warn!(attempt, offset, %error, "Redis write failed; retrying current event");
          tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Err(error) => return Err(error).context("Redis write failed after 5 attempts"),
      }
    }
    bail!("Redis retry loop ended unexpectedly")
  }
}
