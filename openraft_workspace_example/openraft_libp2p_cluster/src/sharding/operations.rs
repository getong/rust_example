use serde::{Deserialize, Serialize};

use super::MigrationTask;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupRecord {
  pub migration: MigrationTask,
  pub completed_unix_ms: u64,
}
