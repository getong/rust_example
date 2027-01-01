//! HTTP response shared by the server and GPUI viewer via a source module.
//! Keep this module storage/runtime independent: only Serde and JSON types.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MigrationRole {
  Source,
  Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentState {
  Migrating,
  Fenced,
  Importing,
  Sealed,
  Completed,
  Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RangeVerification {
  pub rows: u64,
  pub bytes: u64,
  pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationSegment {
  pub migration_id: String,
  pub role: MigrationRole,
  pub start: Option<String>,
  pub end: Option<String>,
  pub state: SegmentState,
  pub attempt: Option<u64>,
  pub batches: u64,
  pub upserts: u64,
  pub deletes: u64,
  pub verification: Option<RangeVerification>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct MigrationMark {
  pub migration_id: String,
  pub role: MigrationRole,
  pub state: SegmentState,
}

/// Explicit value encoding: clients decode JSON once with the HTTP envelope.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
pub enum CellValue {
  Json(sonic_rs::Value),
  Text(String),
  Binary,
  Truncated,
  InvalidJson,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Row {
  pub key: String,
  pub value: CellValue,
  pub key_bytes: usize,
  pub value_bytes: usize,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub migrations: Vec<MigrationMark>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Page {
  pub group_id: String,
  pub column_families: Vec<String>,
  pub column_family: String,
  pub rows: Vec<Row>,
  /// Opaque, URL-safe cursor. Clients must not derive it from preview text.
  pub next: Option<String>,
  #[serde(default)]
  pub migration_segments: Vec<MigrationSegment>,
}
