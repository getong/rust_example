use serde::{Deserialize, Serialize};

use super::{MigrationTask, ShardTopology};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationPhase {
  #[default]
  Queued,
  Running,
  Failed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OperationStatus {
  pub operation_id: String,
  pub migration_id: String,
  pub status: String,
  pub topology_version: u64,
  pub retryable: bool,
  pub last_error: Option<String>,
  pub completed_unix_ms: Option<u64>,
  pub history_capacity: usize,
}

impl ShardTopology {
  pub fn operation_status(&self, operation_id: &str) -> Option<OperationStatus> {
    let matches = |task: &&MigrationTask| task.operation_id.as_deref() == Some(operation_id);
    let (task, status, completed_unix_ms) = if let Some(task) = self.migrations.iter().find(matches)
    {
      (
        task,
        match task.phase {
          MigrationPhase::Queued => "queued",
          MigrationPhase::Running => "running",
          MigrationPhase::Failed => "failed",
        },
        None,
      )
    } else if let Some(task) = self.pending_cleanup.iter().find(matches) {
      (task, "pending_cleanup", None)
    } else {
      let record = self
        .cleanup_history
        .iter()
        .find(|record| record.migration.operation_id.as_deref() == Some(operation_id))?;
      (
        &record.migration,
        "completed",
        Some(record.completed_unix_ms),
      )
    };
    Some(OperationStatus {
      operation_id: operation_id.into(),
      migration_id: task.id.clone(),
      status: status.into(),
      topology_version: self.version,
      retryable: task.phase == MigrationPhase::Failed && status == "failed",
      last_error: if status == "failed" {
        task.last_error.clone()
      } else {
        None
      },
      completed_unix_ms,
      history_capacity: self.operation_history_capacity(),
    })
  }

  pub fn operation_history_capacity(&self) -> usize {
    match self.scheduling_policy.operation_history_capacity {
      0 => 64,
      capacity => capacity.min(4096),
    }
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupRecord {
  pub migration: MigrationTask,
  pub completed_unix_ms: u64,
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn operation_status_survives_restart_and_bounded_history_eviction() {
    let mut topology: ShardTopology =
      sonic_rs::from_str(r#"{"version":7,"next_group_seq":1,"groups":{}}"#).unwrap();
    let mut task: MigrationTask = sonic_rs::from_str(r#"{"id":"mig-1","kind":{"kind":"move"},"source_group":"users","target_group":"users","collection":"users","start":null,"end":null,"target_replicas":{},"operation_id":"subject-scoped-operation"}"#).unwrap();
    topology.migrations.push(task.clone());
    for (phase, status) in [
      (MigrationPhase::Queued, "queued"),
      (MigrationPhase::Running, "running"),
      (MigrationPhase::Failed, "failed"),
    ] {
      topology.migrations[0].phase = phase;
      let restored: ShardTopology =
        sonic_rs::from_slice(&sonic_rs::to_vec(&topology).unwrap()).unwrap();
      let observed = restored
        .operation_status("subject-scoped-operation")
        .unwrap();
      assert_eq!(observed.status, status);
      assert_eq!(observed.retryable, phase == MigrationPhase::Failed);
      assert_eq!(observed.topology_version, 7);
      assert!(restored.operation_status("another-subject").is_none());
    }
    topology.migrations.clear();
    topology.pending_cleanup.push(task.clone());
    assert_eq!(
      topology
        .operation_status("subject-scoped-operation")
        .unwrap()
        .status,
      "pending_cleanup"
    );
    topology.pending_cleanup.clear();
    topology.scheduling_policy.operation_history_capacity = 1;
    topology.remember_completed(&task, 100);
    assert_eq!(
      topology
        .operation_status("subject-scoped-operation")
        .unwrap()
        .completed_unix_ms,
      Some(100)
    );
    task.id = "mig-2".into();
    task.operation_id = Some("next-operation".into());
    topology.remember_completed(&task, 200);
    assert!(
      topology
        .operation_status("subject-scoped-operation")
        .is_none()
    );
    assert_eq!(
      topology.operation_status("next-operation").unwrap().status,
      "completed"
    );
  }
}
