use std::collections::BTreeSet;

use anyhow::ensure;
use serde::{Deserialize, Serialize};

use super::{MigrationTask, ShardTopology};
use crate::GroupId;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationMode {
  #[default]
  Serial,
  ConflictDomains,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MigrationPolicy {
  pub mode: MigrationMode,
  pub max_concurrent: usize,
  pub isolate_target_replicas: bool,
}

impl Default for MigrationPolicy {
  fn default() -> Self {
    Self {
      mode: MigrationMode::Serial,
      max_concurrent: 4,
      isolate_target_replicas: false,
    }
  }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SchedulingPolicy {
  pub write_qps_limit: u64,
  pub read_qps_limit: u64,
  pub hot_key_qps_limit: u64,
  pub min_disk_free_bytes: u64,
  pub min_disk_free_per_mille: u16,
  pub max_pending_compaction_bytes: u64,
  pub max_raft_log_growth_per_sec: u64,
  pub max_recent_leader_changes: u64,
  pub max_recent_leaderless_events: u64,
}

impl MigrationTask {
  pub fn dependencies(&self) -> BTreeSet<&str> {
    BTreeSet::from([self.source_group.as_str(), self.target_group.as_str()])
  }

  pub fn conflicts_with(&self, other: &Self, isolate_target_replicas: bool) -> bool {
    self.id == other.id
      || self.collection == other.collection
      || !self.dependencies().is_disjoint(&other.dependencies())
      || (isolate_target_replicas
        && self
          .target_replicas
          .keys()
          .any(|node| other.target_replicas.contains_key(node)))
  }
}

impl ShardTopology {
  pub fn migration_limit(&self) -> usize {
    match self.migration_policy.mode {
      MigrationMode::Serial => 1,
      MigrationMode::ConflictDomains => self.migration_policy.max_concurrent,
    }
  }

  pub fn collection_busy(&self, collection: &str) -> bool {
    self
      .migrations
      .iter()
      .chain(&self.pending_cleanup)
      .any(|task| {
        self.migration_policy.mode == MigrationMode::Serial || task.collection == collection
      })
  }

  pub fn can_enqueue(&self, task: &MigrationTask) -> Result<(), String> {
    if self.migrations.len() + self.pending_cleanup.len() >= self.migration_limit() {
      return Err("migration concurrency limit reached".into());
    }
    if let Some(active) = self
      .migrations
      .iter()
      .chain(&self.pending_cleanup)
      .find(|active| {
        self.migration_policy.mode == MigrationMode::Serial
          || task.conflicts_with(active, self.migration_policy.isolate_target_replicas)
      })
    {
      return Err(format!("migration conflicts with {}", active.id));
    }
    Ok(())
  }

  pub(super) fn validate_scheduling(&self) -> anyhow::Result<()> {
    ensure!(
      (1 ..= 64).contains(&self.migration_policy.max_concurrent),
      "invalid migration concurrency limit"
    );
    ensure!(
      self.scheduling_policy.min_disk_free_per_mille <= 1000,
      "invalid disk free ratio"
    );
    let tasks: Vec<_> = self
      .migrations
      .iter()
      .chain(&self.pending_cleanup)
      .collect();
    ensure!(
      tasks.len() <= self.migration_limit(),
      "migration concurrency limit exceeded"
    );
    for (index, task) in tasks.iter().enumerate() {
      ensure!(
        task.generation <= self.version.saturating_add(1),
        "migration generation is ahead of topology"
      );
      for other in &tasks[index + 1 ..] {
        ensure!(
          !task.conflicts_with(other, self.migration_policy.isolate_target_replicas),
          "conflicting migration domains: {} and {}",
          task.id,
          other.id
        );
      }
    }
    ensure!(
      self.cleanup_history.len() <= 64,
      "cleanup history limit exceeded"
    );
    Ok(())
  }

  pub(super) fn mark_migration_completed(&mut self, collection: &str, now: u64) {
    self.last_migration_unix_ms = now;
    self
      .collection_last_migration_unix_ms
      .insert(GroupId::from(collection), now);
  }

  pub(crate) fn replay_operation(
    &self,
    operation_id: Option<&str>,
    matches: impl Fn(&MigrationTask) -> bool,
  ) -> Result<Option<MigrationTask>, String> {
    let Some(operation_id) = operation_id else {
      return Ok(None);
    };
    if operation_id.is_empty()
      || operation_id.len() > 128
      || !operation_id.bytes().all(|byte| byte.is_ascii_graphic())
    {
      return Err("operation_id must contain 1 to 128 visible ASCII bytes".into());
    }
    let previous = self
      .migrations
      .iter()
      .chain(&self.pending_cleanup)
      .chain(self.cleanup_history.iter().map(|record| &record.migration))
      .find(|task| task.operation_id.as_deref() == Some(operation_id));
    match previous {
      Some(task) if matches(task) => Ok(Some(task.clone())),
      Some(_) => Err("operation_id was already used for a different migration".into()),
      None => Ok(None),
    }
  }

  pub(super) fn remember_completed(&mut self, task: &MigrationTask, completed_unix_ms: u64) {
    if self
      .cleanup_history
      .iter()
      .any(|record| record.migration.id == task.id)
    {
      return;
    }
    self.cleanup_history.push(super::operations::CleanupRecord {
      migration: task.clone(),
      completed_unix_ms,
    });
    if self.cleanup_history.len() > 64 {
      self.cleanup_history.remove(0);
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn raft_pressure_policy_defaults_and_metadata_round_trip() {
    let legacy: SchedulingPolicy = sonic_rs::from_str(r#"{"min_disk_free_bytes":100}"#).unwrap();
    assert_eq!(legacy.max_raft_log_growth_per_sec, 0);
    assert_eq!(legacy.max_recent_leader_changes, 0);
    assert_eq!(legacy.max_recent_leaderless_events, 0);
    let configured: SchedulingPolicy = sonic_rs::from_str(
      r#"{"max_raft_log_growth_per_sec":1000,"max_recent_leader_changes":3,"max_recent_leaderless_events":2}"#,
    )
    .unwrap();
    assert_eq!(configured.max_raft_log_growth_per_sec, 1000);
    assert_eq!(configured.max_recent_leader_changes, 3);
    assert_eq!(configured.max_recent_leaderless_events, 2);
    let encoded = sonic_rs::to_string(&configured).unwrap();
    assert_eq!(
      sonic_rs::from_str::<SchedulingPolicy>(&encoded).unwrap(),
      configured,
    );
  }
}
