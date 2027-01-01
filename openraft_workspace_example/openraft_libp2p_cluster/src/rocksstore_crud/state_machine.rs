//! RocksDB-backed state machine implementation.

use std::{
  collections::{BTreeMap, HashMap},
  fmt::Debug,
  fs,
  fs::File,
  io,
  io::{Cursor, Write},
  path::{Path, PathBuf},
  sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
  },
};

use futures::{Stream, TryStreamExt};
use openraft::{
  EntryPayload, OptionalSend, RaftSnapshotBuilder, StorageError,
  alias::{LogIdOf, SnapshotMetaOf, SnapshotOf, StoredMembershipOf},
  entry::RaftEntry,
  storage::{EntryResponder, RaftStateMachine},
  type_config::TypeConfigExt,
};
use rayon::prelude::*;
use rocksdb::{DB, WriteOptions};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use super::{OperationTimer, TypeConfig};
use crate::{
  background::{self, WorkClass},
  tasks, types_kv,
};

mod migration_audit;

const SM_META_CF: &str = "sm_meta";
const SM_DATA_CF: &str = "sm_data";
const LAST_APPLIED_LOG_KEY: &str = "last_applied_log";
const LAST_MEMBERSHIP_KEY: &str = "last_membership";
const SNAPSHOT_TMP_SUFFIX: &str = ".tmp";
/// Snapshot files carry a monotonically increasing epoch prefix
/// (`epoch_0000000042-<file_id>`), restored from the directory scan at
/// startup. The epoch makes creation order explicit in the file name — no
/// need to open and deserialize each file to order them — and gives
/// concurrent builders distinct target names.
const SNAPSHOT_EPOCH_PREFIX: &str = "epoch_";
/// Snapshot files kept after a successful write; older ones are pruned so
/// the snapshot directory does not grow without bound.
const SNAPSHOT_RETAIN_COUNT: usize = 3;
const SNAPSHOT_ZSTD_LEVEL: i32 = 3;
const ZSTD_FRAME_MAGIC: &[u8; 4] = b"\x28\xb5\x2f\xfd";

/// Raw key/value pair as yielded by a RocksDB iterator.
type RawKv = (Box<[u8]>, Box<[u8]>);

/// State machine backed by RocksDB for full persistence.
/// All application data is stored directly in the `sm_data` column family.
/// Snapshots are persisted to the `snapshot_dir` directory.
#[derive(Debug, Clone)]
pub struct RocksStateMachine {
  db: Arc<DB>,
  snapshot_dir: PathBuf,
  data: Arc<RwLock<BTreeMap<String, String>>>,
  /// Next snapshot epoch; see `SNAPSHOT_EPOCH_PREFIX`.
  snapshot_epoch: Arc<AtomicU64>,
}

#[derive(Debug)]
enum DataChange {
  Set { key: String, value: String },
  Delete { key: String },
}

impl RocksStateMachine {
  /// Handle to the primary RocksDB. Used by the `KvData` secondary reader to
  /// compare sequence numbers and skip needless catch-up syncs.
  pub fn db(&self) -> Arc<DB> {
    self.db.clone()
  }

  pub(crate) async fn new(
    db: Arc<DB>,
    snapshot_dir: PathBuf,
  ) -> Result<RocksStateMachine, io::Error> {
    // Validate column families exist at construction time
    db.cf_handle(SM_META_CF)
      .ok_or_else(|| io::Error::other(format!("column family `{SM_META_CF}` not found")))?;
    db.cf_handle(SM_DATA_CF)
      .ok_or_else(|| io::Error::other(format!("column family `{SM_DATA_CF}` not found")))?;

    // Create snapshot directory if it doesn't exist
    fs::create_dir_all(&snapshot_dir)?;
    let snapshot_epoch = next_snapshot_epoch(&snapshot_dir)?;
    recover_from_latest_snapshot_if_newer(db.clone(), &snapshot_dir).await?;

    let data = TypeConfig::spawn_blocking({
      let db = db.clone();
      move || -> Result<BTreeMap<String, String>, io::Error> {
        let cf_data = db
          .cf_handle(SM_DATA_CF)
          .ok_or_else(|| io::Error::other(format!("column family `{SM_DATA_CF}` not found")))?;
        let iter = db.iterator_cf(cf_data, rocksdb::IteratorMode::Start);
        // RocksDB iteration is inherently sequential; collect the raw bytes
        // first, then decode them on the rayon pool.
        let raw: Vec<RawKv> = iter
          .collect::<Result<_, _>>()
          .map_err(|e| io::Error::other(e.to_string()))?;
        raw
          .into_par_iter()
          .map(|(key, value)| {
            Ok((
              decode_utf8(key.into_vec(), "snapshot key")?,
              decode_utf8(value.into_vec(), "snapshot value")?,
            ))
          })
          .collect()
      }
    })
    .await??;

    Ok(Self {
      db,
      snapshot_dir,
      data: Arc::new(RwLock::new(data)),
      snapshot_epoch: Arc::new(AtomicU64::new(snapshot_epoch)),
    })
  }

  fn cf_sm_meta(&self) -> &rocksdb::ColumnFamily {
    self
      .db
      .cf_handle(SM_META_CF)
      .expect("column family `sm_meta` not found")
  }

  pub fn kvs(&self) -> Arc<RwLock<BTreeMap<String, String>>> {
    self.data.clone()
  }

  #[allow(clippy::type_complexity)]
  fn get_meta(
    &self,
  ) -> Result<(Option<LogIdOf<TypeConfig>>, StoredMembershipOf<TypeConfig>), StorageError<TypeConfig>>
  {
    let cf = self.cf_sm_meta();

    let last_applied_log = self
      .db
      .get_cf(cf, LAST_APPLIED_LOG_KEY)
      .map_err(|e| StorageError::read(TypeConfig::err_from_error(&e)))?
      .map(|bytes| deserialize(&bytes))
      .transpose()?;

    let last_membership = self
      .db
      .get_cf(cf, LAST_MEMBERSHIP_KEY)
      .map_err(|e| StorageError::read(TypeConfig::err_from_error(&e)))?
      .map(|bytes| deserialize(&bytes))
      .transpose()?
      .unwrap_or_default();

    Ok((last_applied_log, last_membership))
  }
}

#[cfg(test)]
mod tests {
  use std::path::Path;

  use openraft::{
    EntryPayload, RaftTypeConfig,
    alias::LogIdOf,
    entry::RaftEntry,
    storage::{RaftSnapshotBuilder, RaftStateMachine},
    vote::RaftLeaderIdExt,
  };

  use super::*;
  use crate::rocksstore_crud;

  fn log_id(index: u64) -> LogIdOf<TypeConfig> {
    LogIdOf::<TypeConfig>::new(
      <TypeConfig as RaftTypeConfig>::LeaderId::new_committed(
        1,
        rocksstore_crud::RocksNodeId::new("node-a"),
      ),
      index,
    )
  }

  fn set_entry(
    index: u64,
    key: impl Into<String>,
    value: impl Into<String>,
  ) -> <TypeConfig as RaftTypeConfig>::Entry {
    <TypeConfig as RaftTypeConfig>::Entry::new(
      log_id(index),
      EntryPayload::Normal(types_kv::Request::Set {
        key: key.into(),
        value: value.into(),
      }),
    )
  }

  async fn apply_entries(
    sm: &mut RocksStateMachine,
    entries: Vec<<TypeConfig as RaftTypeConfig>::Entry>,
  ) {
    sm.apply(futures::stream::iter(
      entries.into_iter().map(|entry| Ok((entry, None))),
    ))
    .await
    .expect("apply entries");
  }

  fn remove_non_snapshot_files(path: &Path) {
    for entry in fs::read_dir(path).expect("read db dir") {
      let entry = entry.expect("db dir entry");
      if entry.file_name() == "snapshots" {
        continue;
      }

      let path = entry.path();
      if path.is_dir() {
        fs::remove_dir_all(&path).expect("remove db child dir");
      } else {
        fs::remove_file(&path).expect("remove db child file");
      }
    }
  }

  fn req_entry(index: u64, req: types_kv::Request) -> <TypeConfig as RaftTypeConfig>::Entry {
    <TypeConfig as RaftTypeConfig>::Entry::new(log_id(index), EntryPayload::Normal(req))
  }

  async fn apply_reqs(sm: &mut RocksStateMachine, base: u64, reqs: Vec<types_kv::Request>) {
    let entries: Vec<_> = reqs
      .into_iter()
      .enumerate()
      .map(|(i, r)| req_entry(base + i as u64, r))
      .collect();
    apply_entries(sm, entries).await;
  }

  mod migration_audit_tests;

  #[tokio::test]
  async fn topology_cas_rejects_exhausted_version_without_changing_either_view() {
    let directory = tempfile::tempdir().unwrap();
    let (_log, mut machine) = rocksstore_crud::new::<TypeConfig, _>(directory.path())
      .await
      .unwrap();
    apply_reqs(
      &mut machine,
      1,
      vec![
        types_kv::Request::Set {
          key: types_kv::SHARD_TOPOLOGY_VERSION_KEY.into(),
          value: (u64::MAX - 1).to_string(),
        },
        types_kv::Request::ShardTopologyCas {
          expected_version: u64::MAX - 1,
          data: "last valid topology".into(),
        },
        types_kv::Request::ShardTopologyCas {
          expected_version: u64::MAX,
          data: "must not overwrite".into(),
        },
      ],
    )
    .await;
    assert_both_views(
      &machine,
      types_kv::SHARD_TOPOLOGY_VERSION_KEY,
      Some(&u64::MAX.to_string()),
    )
    .await;
    assert_both_views(
      &machine,
      types_kv::SHARD_TOPOLOGY_KEY,
      Some("last valid topology"),
    )
    .await;
  }

  async fn assert_both_views(sm: &RocksStateMachine, key: &str, expected: Option<&str>) {
    let cf = sm.db.cf_handle(SM_DATA_CF).unwrap();
    let in_db = sm
      .db
      .get_cf(&cf, key.as_bytes())
      .unwrap()
      .map(|v| String::from_utf8(v.to_vec()).unwrap());
    assert_eq!(
      in_db.as_deref(),
      expected,
      "rocksdb value mismatch for key {key:?}"
    );
    let in_mem = sm.data.read().await.get(key).cloned();
    assert_eq!(
      in_mem.as_deref(),
      expected,
      "memory map mismatch for key {key:?}"
    );
  }

  #[tokio::test]
  async fn shard_fence_cas_and_range_ops_are_atomic() {
    use types_kv::KvPair;

    let temp = tempfile::tempdir().expect("create temp dir");
    let (_log_store, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
      .await
      .expect("open store");

    apply_reqs(
      &mut sm,
      1,
      vec![
        types_kv::Request::Set {
          key: "a".into(),
          value: "1".into(),
        },
        types_kv::Request::Set {
          key: "b".into(),
          value: "2".into(),
        },
        types_kv::Request::Set {
          key: "c".into(),
          value: "3".into(),
        },
      ],
    )
    .await;
    assert_both_views(&sm, "b", Some("2")).await;

    apply_reqs(
      &mut sm,
      10,
      vec![types_kv::Request::FenceRange {
        id: "f1".into(),
        start: Some("b".into()),
        end: None,
      }],
    )
    .await;
    assert!(
      sm.data
        .read()
        .await
        .get(types_kv::RANGE_FENCE_STATE_KEY)
        .is_some()
    );

    apply_reqs(
      &mut sm,
      20,
      vec![
        types_kv::Request::Set {
          key: "b".into(),
          value: "changed".into(),
        },
        types_kv::Request::Set {
          key: "d".into(),
          value: "blocked".into(),
        },
        types_kv::Request::Delete { key: "c".into() },
        types_kv::Request::Set {
          key: "a".into(),
          value: "10".into(),
        },
        types_kv::Request::ApplyRange {
          start: None,
          end: None,
          clear_range: true,
          entries: Vec::new(),
        },
      ],
    )
    .await;
    assert_both_views(&sm, "b", Some("2")).await;
    assert_both_views(&sm, "d", None).await;
    assert_both_views(&sm, "c", Some("3")).await;
    assert_both_views(&sm, "a", Some("10")).await;

    apply_reqs(
      &mut sm,
      30,
      vec![
        types_kv::Request::ShardTopologyCas {
          expected_version: 5,
          data: "{\"v\":99}".into(),
        },
        types_kv::Request::ShardTopologyCas {
          expected_version: 0,
          data: "{\"v\":1}".into(),
        },
        types_kv::Request::ShardTopologyCas {
          expected_version: 0,
          data: "{\"v\":2}".into(),
        },
      ],
    )
    .await;
    assert_both_views(&sm, types_kv::SHARD_TOPOLOGY_VERSION_KEY, Some("1")).await;
    assert_both_views(&sm, types_kv::SHARD_TOPOLOGY_KEY, Some("{\"v\":1}")).await;

    let target_temp = tempfile::tempdir().expect("target temp dir");
    let (_ls2, mut target_sm) = rocksstore_crud::new::<TypeConfig, _>(target_temp.path())
      .await
      .expect("open target store");
    apply_reqs(
      &mut target_sm,
      1,
      vec![
        types_kv::Request::Set {
          key: "b".into(),
          value: "stale".into(),
        },
        types_kv::Request::Set {
          key: "e".into(),
          value: "stale-e".into(),
        },
        types_kv::Request::Set {
          key: "stale-only".into(),
          value: "x".into(),
        },
        types_kv::Request::Set {
          key: "\0keep-internal".into(),
          value: "internal".into(),
        },
      ],
    )
    .await;
    apply_reqs(
      &mut target_sm,
      10,
      vec![
        types_kv::Request::Set {
          key: "e".into(),
          value: "same-batch".into(),
        },
        types_kv::Request::ApplyRange {
          start: Some("b".into()),
          end: Some("f".into()),
          clear_range: true,
          entries: vec![
            KvPair {
              key: "b".into(),
              value: "20".into(),
            },
            KvPair {
              key: "c".into(),
              value: "30".into(),
            },
          ],
        },
        types_kv::Request::DeleteRange {
          start: Some("c".into()),
          end: None,
        },
      ],
    )
    .await;
    assert_both_views(&target_sm, "b", Some("20")).await;
    assert_both_views(&target_sm, "c", None).await;
    assert_both_views(&target_sm, "e", None).await;
    assert_both_views(&target_sm, "stale-only", None).await;
    assert_both_views(&target_sm, "\0keep-internal", Some("internal")).await;
  }

  #[tokio::test]
  async fn shard_size_stats_track_utf8_updates_deletes_and_weighted_split() {
    let temp = tempfile::tempdir().unwrap();
    let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
      .await
      .unwrap();
    apply_reqs(
      &mut sm,
      1,
      vec![
        types_kv::Request::Set {
          key: "".into(),
          value: "x".repeat(100),
        },
        types_kv::Request::Set {
          key: "b".into(),
          value: "中".into(),
        },
        types_kv::Request::Set {
          key: "c".into(),
          value: "1".into(),
        },
        types_kv::Request::Set {
          key: "d".into(),
          value: "2".into(),
        },
        types_kv::Request::Set {
          key: "\0internal".into(),
          value: "x".repeat(1000),
        },
      ],
    )
    .await;
    let disk = crate::store::KvData::open(sm.db(), temp.path()).unwrap();
    let memory = disk.clone().with_memory_kvs(sm.data.clone());
    for reader in [&disk, &memory] {
      assert_eq!(
        reader
          .user_range_size_stats(&None, &None, true)
          .await
          .unwrap(),
        (4, 108, Some("b".into()))
      );
      assert_eq!(
        reader.user_range_stats(&None, &None).await.unwrap(),
        (4, Some("c".into()))
      );
      assert_eq!(
        reader
          .user_range_size_stats(&Some("b".into()), &Some("d".into()), true)
          .await
          .unwrap(),
        (2, 6, Some("c".into()))
      );
    }
    apply_reqs(
      &mut sm,
      6,
      vec![
        types_kv::Request::Delete { key: "".into() },
        types_kv::Request::Set {
          key: "b".into(),
          value: "".into(),
        },
      ],
    )
    .await;
    for reader in [&disk, &memory] {
      assert_eq!(
        reader
          .user_range_size_stats(&None, &None, true)
          .await
          .unwrap(),
        (3, 5, Some("d".into()))
      );
      assert_eq!(
        reader
          .user_range_size_stats(&Some("d".into()), &None, true)
          .await
          .unwrap(),
        (1, 2, None)
      );
    }
  }

  #[tokio::test]
  async fn range_migration_tracks_live_writes_and_deletes_across_restart() {
    use types_kv::{KvPair, MigrationEntry, RangeFence, Request};

    let temp = tempfile::tempdir().unwrap();
    let range = RangeFence {
      id: "mig-live".into(),
      start: None,
      end: Some("z".into()),
    };
    {
      let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
        .await
        .unwrap();
      apply_reqs(
        &mut sm,
        1,
        vec![
          Request::Set {
            key: "".into(),
            value: "empty".into(),
          },
          Request::Set {
            key: "b".into(),
            value: "old".into(),
          },
        ],
      )
      .await;
      let reader = crate::store::KvData::open(sm.db(), temp.path()).unwrap();
      let (page, done) = reader
        .entries_in_range(None, None, None, 1, 1024)
        .await
        .unwrap();
      assert!(!done);
      assert_eq!(page, vec![(String::new(), "empty".into())]);
      assert_eq!(
        reader.user_range_stats(&None, &None).await.unwrap(),
        (2, Some("b".into()))
      );
      apply_reqs(
        &mut sm,
        3,
        vec![
          Request::BeginRangeMigration {
            range: range.clone(),
          },
          Request::Set {
            key: "a".into(),
            value: "new".into(),
          },
          Request::BatchSet {
            entries: vec![KvPair {
              key: "b".into(),
              value: "updated".into(),
            }],
          },
          Request::Delete { key: "".into() },
          Request::Delete {
            key: "missing".into(),
          },
          Request::Set {
            key: "zz".into(),
            value: "outside".into(),
          },
        ],
      )
      .await;
      assert_both_views(&sm, "a", Some("new")).await;
      assert_both_views(&sm, "b", Some("updated")).await;
      assert_both_views(&sm, "", None).await;
    }
    let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
      .await
      .unwrap();
    let reader = crate::store::KvData::open(sm.db(), temp.path()).unwrap();
    let (first, done) = reader
      .migration_changes(range.id.clone(), None, 2, 1024)
      .await
      .unwrap();
    assert!(!done);
    assert_eq!(
      first,
      vec![
        MigrationEntry {
          key: "".into(),
          value: None
        },
        MigrationEntry {
          key: "a".into(),
          value: Some("new".into())
        },
      ]
    );
    let (last, done) = reader
      .migration_changes(range.id.clone(), Some("a".into()), 2, 1024)
      .await
      .unwrap();
    assert!(done);
    assert_eq!(
      last,
      vec![
        MigrationEntry {
          key: "b".into(),
          value: Some("updated".into())
        },
        MigrationEntry {
          key: "missing".into(),
          value: None
        },
      ]
    );
    apply_reqs(
      &mut sm,
      20,
      vec![
        Request::FenceRange {
          id: range.id.clone(),
          start: range.start.clone(),
          end: range.end.clone(),
        },
        Request::Set {
          key: "a".into(),
          value: "blocked".into(),
        },
        Request::CompleteRangeMigration {
          id: range.id.clone(),
        },
        Request::CompleteRangeMigration {
          id: range.id.clone(),
        },
        Request::BeginRangeMigration {
          range: range.clone(),
        },
      ],
    )
    .await;
    assert_both_views(&sm, "a", None).await;
    assert_both_views(&sm, "zz", Some("outside")).await;
    assert_both_views(&sm, types_kv::RANGE_MIGRATION_STATE_KEY, None).await;
    assert!(
      reader
        .migration_changes(range.id, None, 10, 1024)
        .await
        .unwrap()
        .0
        .is_empty()
    );
  }

  #[tokio::test]
  async fn import_attempts_reject_delayed_batches_and_preserve_sealed_data() {
    use types_kv::{MigrationEntry, RangeFence, RangeImport, Request};

    let temp = tempfile::tempdir().unwrap();
    let range = RangeFence {
      id: "mig-import".into(),
      start: None,
      end: None,
    };
    {
      let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
        .await
        .unwrap();
      apply_reqs(
        &mut sm,
        1,
        vec![
          Request::PrepareRangeImport {
            range: range.clone(),
            attempt: 10,
          },
          Request::ImportMigrationBatch {
            id: range.id.clone(),
            attempt: 10,
            batch_seq: 0,
            entries: vec![
              MigrationEntry {
                key: "".into(),
                value: Some("empty".into()),
              },
              MigrationEntry {
                key: "a".into(),
                value: Some("old".into()),
              },
            ],
          },
          Request::PrepareRangeImport {
            range: range.clone(),
            attempt: 20,
          },
          Request::ImportMigrationBatch {
            id: range.id.clone(),
            attempt: 20,
            batch_seq: 0,
            entries: vec![
              MigrationEntry {
                key: "a".into(),
                value: Some("current".into()),
              },
              MigrationEntry {
                key: "gone".into(),
                value: Some("delete-me".into()),
              },
            ],
          },
          Request::ImportMigrationBatch {
            id: range.id.clone(),
            attempt: 20,
            batch_seq: 1,
            entries: vec![
              MigrationEntry {
                key: "gone".into(),
                value: None,
              },
              MigrationEntry {
                key: "a".into(),
                value: Some("latest".into()),
              },
            ],
          },
          Request::ImportMigrationBatch {
            id: range.id.clone(),
            attempt: 20,
            batch_seq: 0,
            entries: vec![MigrationEntry {
              key: "a".into(),
              value: Some("delayed-same-attempt".into()),
            }],
          },
          Request::ImportMigrationBatch {
            id: range.id.clone(),
            attempt: 20,
            batch_seq: 3,
            entries: vec![MigrationEntry {
              key: "a".into(),
              value: Some("out-of-order".into()),
            }],
          },
          Request::SealRangeImport {
            id: range.id.clone(),
            attempt: 20,
            batches: 4,
          },
          Request::PrepareRangeImport {
            range: range.clone(),
            attempt: 10,
          },
          Request::ImportMigrationBatch {
            id: range.id.clone(),
            attempt: 10,
            batch_seq: 0,
            entries: vec![MigrationEntry {
              key: "a".into(),
              value: Some("delayed".into()),
            }],
          },
          Request::SealRangeImport {
            id: range.id.clone(),
            attempt: 10,
            batches: 1,
          },
        ],
      )
      .await;
      let state: RangeImport =
        sonic_rs::from_str(&sm.data.read().await[types_kv::RANGE_IMPORT_STATE_KEY]).unwrap();
      assert!(!state.sealed);
      assert_eq!(state.attempt, 20);
      assert_both_views(&sm, "a", Some("latest")).await;
      assert_both_views(&sm, "", None).await;
      assert_both_views(&sm, "gone", None).await;
      apply_reqs(
        &mut sm,
        30,
        vec![Request::SealRangeImport {
          id: range.id.clone(),
          attempt: 20,
          batches: 2,
        }],
      )
      .await;
    }
    let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
      .await
      .unwrap();
    apply_reqs(
      &mut sm,
      40,
      vec![
        Request::Set {
          key: "a".into(),
          value: "after-cutover".into(),
        },
        Request::PrepareRangeImport {
          range: range.clone(),
          attempt: 50,
        },
        Request::ImportMigrationBatch {
          id: range.id.clone(),
          attempt: 20,
          batch_seq: 2,
          entries: vec![MigrationEntry {
            key: "a".into(),
            value: Some("delayed-after-seal".into()),
          }],
        },
      ],
    )
    .await;
    assert_both_views(&sm, "a", Some("after-cutover")).await;
    let state: RangeImport =
      sonic_rs::from_str(&sm.data.read().await[types_kv::RANGE_IMPORT_STATE_KEY]).unwrap();
    assert!(state.sealed);
    assert_eq!(state.attempt, 20);
  }

  #[tokio::test]
  async fn merged_imports_reactivate_only_their_range_and_reject_late_batches_after_restart() {
    use types_kv::{MigrationEntry, RangeFence, Request};

    let temp = tempfile::tempdir().unwrap();
    let middle = RangeFence {
      id: "merge-middle".into(),
      start: Some("m".into()),
      end: Some("t".into()),
    };
    let right = RangeFence {
      id: "merge-right".into(),
      start: Some("t".into()),
      end: None,
    };
    {
      let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
        .await
        .unwrap();
      apply_reqs(
        &mut sm,
        1,
        vec![
          Request::set("a", "left"),
          Request::set("z", "right"),
          Request::FenceRange {
            id: "old-split".into(),
            start: None,
            end: None,
          },
          Request::PrepareRangeImport {
            range: middle.clone(),
            attempt: 10,
          },
          Request::ImportMigrationBatch {
            id: middle.id.clone(),
            attempt: 10,
            batch_seq: 0,
            entries: vec![MigrationEntry {
              key: "n".into(),
              value: Some("imported".into()),
            }],
          },
          Request::SealRangeImport {
            id: middle.id.clone(),
            attempt: 10,
            batches: 1,
          },
          Request::set("n", "blocked-before-activation"),
        ],
      )
      .await;
      assert_both_views(&sm, "n", Some("imported")).await;
      apply_reqs(
        &mut sm,
        20,
        vec![
          Request::ActivateRangeImport {
            id: middle.id.clone(),
          },
          Request::ActivateRangeImport {
            id: middle.id.clone(),
          },
          Request::set("n", "after-merge"),
          Request::set("a", "blocked-left"),
          Request::set("z", "blocked-right"),
          Request::PrepareRangeImport {
            range: middle.clone(),
            attempt: 30,
          },
          Request::PrepareRangeImport {
            range: right.clone(),
            attempt: 40,
          },
          Request::ImportMigrationBatch {
            id: right.id.clone(),
            attempt: 40,
            batch_seq: 0,
            entries: vec![MigrationEntry {
              key: "z".into(),
              value: Some("new-right".into()),
            }],
          },
          Request::SealRangeImport {
            id: right.id.clone(),
            attempt: 40,
            batches: 1,
          },
          Request::ActivateRangeImport {
            id: right.id.clone(),
          },
          Request::ImportMigrationBatch {
            id: middle.id.clone(),
            attempt: 10,
            batch_seq: 1,
            entries: vec![MigrationEntry {
              key: "n".into(),
              value: Some("stale".into()),
            }],
          },
        ],
      )
      .await;
      assert_both_views(&sm, "a", Some("left")).await;
      assert_both_views(&sm, "n", Some("after-merge")).await;
      assert_both_views(&sm, "z", Some("new-right")).await;
      let fences: Vec<RangeFence> =
        sonic_rs::from_str(&sm.data.read().await[types_kv::RANGE_FENCE_STATE_KEY]).unwrap();
      assert_eq!(fences.len(), 1);
      assert_eq!(fences[0].start, None);
      assert_eq!(fences[0].end.as_deref(), Some("m"));
    }
    let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
      .await
      .unwrap();
    let left = RangeFence {
      id: "merge-left".into(),
      start: None,
      end: Some("m".into()),
    };
    apply_reqs(
      &mut sm,
      50,
      vec![
        Request::PrepareRangeImport {
          range: middle,
          attempt: 100,
        },
        Request::PrepareRangeImport {
          range: left.clone(),
          attempt: 110,
        },
        Request::ImportMigrationBatch {
          id: left.id.clone(),
          attempt: 110,
          batch_seq: 0,
          entries: vec![
            MigrationEntry {
              key: "".into(),
              value: Some("empty".into()),
            },
            MigrationEntry {
              key: "a".into(),
              value: Some("new-left".into()),
            },
          ],
        },
        Request::SealRangeImport {
          id: left.id.clone(),
          attempt: 110,
          batches: 1,
        },
        Request::ActivateRangeImport { id: left.id },
      ],
    )
    .await;
    assert_both_views(&sm, "n", Some("after-merge")).await;
    assert_both_views(&sm, "z", Some("new-right")).await;
    assert_both_views(&sm, "a", Some("new-left")).await;
    assert_both_views(&sm, "", Some("empty")).await;
    let fences: Vec<RangeFence> =
      sonic_rs::from_str(&sm.data.read().await[types_kv::RANGE_FENCE_STATE_KEY]).unwrap();
    assert!(fences.is_empty());
  }

  #[tokio::test]
  async fn legacy_sealed_import_allows_a_new_range_without_replaying_the_old_import() {
    use types_kv::{MigrationEntry, RangeFence, Request};

    let temp = tempfile::tempdir().unwrap();
    let (_logs, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
      .await
      .unwrap();
    let old = RangeFence {
      id: "legacy-split".into(),
      start: Some("m".into()),
      end: None,
    };
    let incoming = RangeFence {
      id: "new-merge".into(),
      start: None,
      end: Some("m".into()),
    };
    apply_reqs(
      &mut sm,
      1,
      vec![
        Request::PrepareRangeImport {
          range: old.clone(),
          attempt: 1,
        },
        Request::ImportMigrationBatch {
          id: old.id.clone(),
          attempt: 1,
          batch_seq: 0,
          entries: vec![MigrationEntry {
            key: "z".into(),
            value: Some("old".into()),
          }],
        },
        Request::SealRangeImport {
          id: old.id.clone(),
          attempt: 1,
          batches: 1,
        },
        Request::set("z", "updated"),
        Request::PrepareRangeImport {
          range: incoming.clone(),
          attempt: 10,
        },
        Request::ImportMigrationBatch {
          id: incoming.id.clone(),
          attempt: 10,
          batch_seq: 0,
          entries: vec![MigrationEntry {
            key: "a".into(),
            value: Some("left".into()),
          }],
        },
        Request::PrepareRangeImport {
          range: old,
          attempt: 20,
        },
        Request::SealRangeImport {
          id: incoming.id.clone(),
          attempt: 10,
          batches: 1,
        },
        Request::ActivateRangeImport { id: incoming.id },
      ],
    )
    .await;
    assert_both_views(&sm, "a", Some("left")).await;
    assert_both_views(&sm, "z", Some("updated")).await;
    assert!(
      !sm
        .data
        .read()
        .await
        .contains_key(types_kv::RANGE_IMPORT_STATE_KEY)
    );
  }

  #[tokio::test]
  async fn rocks_state_machine_reopens_rocksdb_data_and_meta() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let expected_log_id = log_id(1);

    {
      let (_log_store, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
        .await
        .expect("open store");
      apply_entries(&mut sm, vec![set_entry(1, "alpha", "one")]).await;
      let (last_applied, _) = sm.applied_state().await.expect("applied state");
      assert_eq!(Some(expected_log_id.clone()), last_applied);
    }

    {
      let (_log_store, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
        .await
        .expect("reopen store");
      let (last_applied, _) = sm.applied_state().await.expect("reopened applied state");
      assert_eq!(Some(expected_log_id), last_applied);
      assert_eq!(
        Some("one".to_string()),
        sm.kvs().read().await.get("alpha").cloned()
      );
    }
  }

  #[tokio::test]
  async fn rocks_state_machine_restores_from_snapshot_when_rocksdb_is_missing() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let expected_log_id = log_id(1);

    {
      let (_log_store, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
        .await
        .expect("open store");
      apply_entries(&mut sm, vec![set_entry(1, "alpha", "one")]).await;
      sm.build_snapshot().await.expect("build snapshot");
    }

    remove_non_snapshot_files(temp.path());

    {
      let (_log_store, mut sm) = rocksstore_crud::new::<TypeConfig, _>(temp.path())
        .await
        .expect("reopen store from snapshot");
      let (last_applied, _) = sm.applied_state().await.expect("restored applied state");
      assert_eq!(Some(expected_log_id), last_applied);
      assert_eq!(
        Some("one".to_string()),
        sm.kvs().read().await.get("alpha").cloned()
      );
    }
  }

  #[test]
  fn persisted_snapshot_is_zstd_compressed_and_round_trips() {
    let temp = tempfile::tempdir().expect("create temp dir");
    let snapshot = SnapshotFile {
      meta: SnapshotMetaOf::<TypeConfig> {
        last_log_id: Some(log_id(7)),
        last_membership: StoredMembershipOf::<TypeConfig>::default(),
      },
      file_id: "compressed-snapshot".to_string(),
      data: vec![(b"key".to_vec(), vec![b'x'; 32 * 1024])],
    };
    let raw_size = serialize_io(&snapshot)
      .expect("serialize raw snapshot")
      .len();

    let persisted_size =
      write_snapshot_file(temp.path(), "snapshot", &snapshot).expect("write snapshot");
    let bytes = fs::read(temp.path().join("snapshot")).expect("read snapshot bytes");
    assert!(bytes.starts_with(ZSTD_FRAME_MAGIC));
    assert_eq!(persisted_size, bytes.len() as u64);
    assert!(bytes.len() < raw_size);

    let restored = read_snapshot_file(&temp.path().join("snapshot")).expect("read snapshot");
    assert_eq!(restored.meta.last_log_id, snapshot.meta.last_log_id);
    assert_eq!(restored.file_id, snapshot.file_id);
    assert_eq!(restored.data, snapshot.data);
  }

  #[test]
  fn legacy_uncompressed_snapshot_still_loads() {
    #[derive(Serialize)]
    struct LegacySnapshotFile {
      meta: SnapshotMetaOf<TypeConfig>,
      data: Vec<(Vec<u8>, Vec<u8>)>,
    }

    let temp = tempfile::tempdir().expect("create temp dir");
    let path = temp.path().join("legacy-snapshot");
    let snapshot = LegacySnapshotFile {
      meta: SnapshotMetaOf::<TypeConfig> {
        last_log_id: Some(log_id(3)),
        last_membership: StoredMembershipOf::<TypeConfig>::default(),
      },
      data: vec![(b"alpha".to_vec(), b"one".to_vec())],
    };
    fs::write(
      &path,
      serialize_io(&snapshot).expect("serialize legacy snapshot"),
    )
    .expect("write legacy snapshot");

    let restored = read_snapshot_file(&path).expect("read legacy snapshot");
    assert_eq!(restored.meta.last_log_id, snapshot.meta.last_log_id);
    assert_eq!(restored.file_id, "legacy-snapshot");
    assert_eq!(restored.data, snapshot.data);
  }
}

fn deserialize<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, StorageError<TypeConfig>> {
  sonic_rs::from_slice(bytes).map_err(|e| StorageError::read(TypeConfig::err_from_error(&e)))
}

fn serialize_io<T: Serialize>(value: &T) -> Result<Vec<u8>, io::Error> {
  sonic_rs::to_vec(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn deserialize_io<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, io::Error> {
  sonic_rs::from_slice(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Write options for raft storage. The WAL is always enabled; whether each
/// write batch also fsyncs it is governed by the hot-reloadable
/// `rocksdb_sync_writes` runtime config (default `true` = strong single-node
/// durability; `false` trades crash durability for throughput and relies on
/// raft replication — see [`crate::runtime_config::RuntimeConfig`]).
fn durable_write_options() -> WriteOptions {
  let mut opts = WriteOptions::default();
  opts.set_sync(crate::runtime_config::current().rocksdb_sync_writes);
  opts.disable_wal(false);
  opts
}

fn write_batch_sync(db: &DB, batch: rocksdb::WriteBatch) -> Result<(), io::Error> {
  db.write_opt(batch, &durable_write_options())
    .map_err(|e| io::Error::other(e.to_string()))
}

fn decode_utf8(bytes: Vec<u8>, what: &str) -> Result<String, io::Error> {
  String::from_utf8(bytes)
    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{what}: {e}")))
}

fn snapshot_data_to_map(
  data: &[(Vec<u8>, Vec<u8>)],
) -> Result<BTreeMap<String, String>, io::Error> {
  data
    .par_iter()
    .map(|(key, value)| {
      Ok((
        decode_utf8(key.clone(), "snapshot key")?,
        decode_utf8(value.clone(), "snapshot value")?,
      ))
    })
    .collect()
}

fn apply_memory_changes(map: &mut BTreeMap<String, String>, changes: Vec<DataChange>) {
  for change in changes {
    match change {
      DataChange::Set { key, value } => {
        map.insert(key, value);
      }
      DataChange::Delete { key } => {
        map.remove(&key);
      }
    }
  }
}

fn read_sm_value(
  db: &DB,
  cf_data: &impl rocksdb::AsColumnFamilyRef,
  overlay: &HashMap<String, Option<String>>,
  key: &str,
) -> io::Result<Option<String>> {
  if let Some(pending) = overlay.get(key) {
    return Ok(pending.clone());
  }
  db.get_cf(cf_data, key.as_bytes())
    .map_err(|err| io::Error::other(err.to_string()))?
    .map(|bytes| String::from_utf8(bytes).map_err(io::Error::other))
    .transpose()
}

fn read_range_fences(
  db: &DB,
  cf_data: &impl rocksdb::AsColumnFamilyRef,
  overlay: &HashMap<String, Option<String>>,
) -> io::Result<Vec<types_kv::RangeFence>> {
  match read_sm_value(db, cf_data, overlay, types_kv::RANGE_FENCE_STATE_KEY)? {
    Some(raw) if !raw.is_empty() => sonic_rs::from_str(&raw)
      .map_err(|err| io::Error::other(format!("decode range fences: {err}"))),
    _ => Ok(Vec::new()),
  }
}

fn range_upper_bytes(end: &Option<String>) -> Vec<u8> {
  end
    .as_deref()
    .map(|s| s.as_bytes().to_vec())
    .unwrap_or_else(|| vec![0xFF; 8])
}

fn range_lower_user_bytes(start: &Option<String>) -> Vec<u8> {
  start
    .as_deref()
    .map(|s| s.as_bytes().to_vec())
    .filter(|bytes| bytes.as_slice() >= b"\x01".as_slice())
    .unwrap_or_else(|| b"\x01".to_vec())
}

fn record_kv_write(
  batch: &mut rocksdb::WriteBatch,
  cf_data: &impl rocksdb::AsColumnFamilyRef,
  overlay: &mut HashMap<String, Option<String>>,
  data_changes: &mut Vec<DataChange>,
  key: String,
  value: Option<String>,
) {
  match &value {
    Some(value) => batch.put_cf(cf_data, key.as_bytes(), value.as_bytes()),
    None => batch.delete_cf(cf_data, key.as_bytes()),
  }
  overlay.insert(key.clone(), value.clone());
  match value {
    Some(value) => data_changes.push(DataChange::Set { key, value }),
    None => data_changes.push(DataChange::Delete { key }),
  }
}

fn apply_range_delete(
  db: &DB,
  cf_data: &impl rocksdb::AsColumnFamilyRef,
  batch: &mut rocksdb::WriteBatch,
  overlay: &mut HashMap<String, Option<String>>,
  data_changes: &mut Vec<DataChange>,
  start: &Option<String>,
  end: &Option<String>,
) -> io::Result<()> {
  let mut keys_to_delete = std::collections::BTreeSet::new();
  let lower = range_lower_user_bytes(start);
  let upper = range_upper_bytes(end);
  if lower < upper {
    let iter = db.iterator_cf(
      cf_data,
      rocksdb::IteratorMode::From(lower.as_slice(), rocksdb::Direction::Forward),
    );
    for item in iter {
      let (key, _) = item.map_err(|err| io::Error::other(err.to_string()))?;
      if key.as_ref() >= upper.as_slice() {
        break;
      }
      if key.starts_with(types_kv::INTERNAL_KEY_PREFIX.as_bytes()) {
        continue;
      }
      let key = String::from_utf8(key.into_vec()).map_err(io::Error::other)?;
      if types_kv::key_in_bounds(&key, start, end) {
        keys_to_delete.insert(key);
      }
    }
  }
  for key in overlay.keys() {
    if !key.starts_with(types_kv::INTERNAL_KEY_PREFIX) && types_kv::key_in_bounds(key, start, end) {
      keys_to_delete.insert(key.clone());
    }
  }
  if types_kv::key_in_bounds("", start, end) {
    let empty_exists = match overlay.get("") {
      Some(value) => value.is_some(),
      None => db
        .get_cf(cf_data, b"")
        .map_err(|err| io::Error::other(err.to_string()))?
        .is_some(),
    };
    if empty_exists {
      keys_to_delete.insert(String::new());
    }
  }
  for key in keys_to_delete {
    record_kv_write(batch, cf_data, overlay, data_changes, key, None);
  }
  Ok(())
}

fn apply_kv_write_request(
  db: &DB,
  cf_data: &impl rocksdb::AsColumnFamilyRef,
  batch: &mut rocksdb::WriteBatch,
  overlay: &mut HashMap<String, Option<String>>,
  data_changes: &mut Vec<DataChange>,
  req: types_kv::Request,
  responder_present: bool,
) -> io::Result<types_kv::Response> {
  let audit_event = migration_audit::Event::from_request(&req);
  let changes_start = data_changes.len();
  let response = apply_kv_write_request_inner(
    db,
    cf_data,
    batch,
    overlay,
    data_changes,
    req,
    responder_present,
  )?;
  if let Some(raw) = read_sm_value(db, cf_data, overlay, types_kv::RANGE_MIGRATION_STATE_KEY)? {
    let range: types_kv::RangeFence = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
    let prefix = types_kv::migration_dirty_prefix(&range.id);
    let dirty_keys: std::collections::BTreeSet<String> = data_changes[changes_start ..]
      .iter()
      .filter_map(|change| {
        let key = match change {
          DataChange::Set { key, .. } | DataChange::Delete { key } => key,
        };
        (!key.starts_with(types_kv::INTERNAL_KEY_PREFIX) && range.contains(key))
          .then(|| format!("{prefix}{key}"))
      })
      .collect();
    for key in dirty_keys {
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        key,
        Some(String::new()),
      );
    }
  }
  if !matches!(
    response.value.as_deref(),
    Some(types_kv::MIGRATION_REJECTED_RESPONSE | types_kv::RANGE_FENCED_RESPONSE)
  ) {
    migration_audit::record(db, cf_data, batch, overlay, data_changes, audit_event)?;
  }
  Ok(response)
}

fn apply_kv_write_request_inner(
  db: &DB,
  cf_data: &impl rocksdb::AsColumnFamilyRef,
  batch: &mut rocksdb::WriteBatch,
  overlay: &mut HashMap<String, Option<String>>,
  data_changes: &mut Vec<DataChange>,
  req: types_kv::Request,
  responder_present: bool,
) -> io::Result<types_kv::Response> {
  use types_kv::Request;
  match req {
    Request::Set { key, value } => {
      if !key.starts_with(types_kv::INTERNAL_KEY_PREFIX)
        && read_range_fences(db, cf_data, overlay)?
          .iter()
          .any(|fence| fence.contains(&key))
      {
        return Ok(types_kv::Response::new(types_kv::RANGE_FENCED_RESPONSE));
      }
      let response = if responder_present {
        types_kv::Response::new(value.clone())
      } else {
        types_kv::Response::none()
      };
      record_kv_write(batch, cf_data, overlay, data_changes, key, Some(value));
      Ok(response)
    }
    Request::Delete { key } => {
      if !key.starts_with(types_kv::INTERNAL_KEY_PREFIX)
        && read_range_fences(db, cf_data, overlay)?
          .iter()
          .any(|fence| fence.contains(&key))
      {
        return Ok(types_kv::Response::new(types_kv::RANGE_FENCED_RESPONSE));
      }
      record_kv_write(batch, cf_data, overlay, data_changes, key, None);
      Ok(types_kv::Response::none())
    }
    Request::BatchSet { entries } => {
      let fences = read_range_fences(db, cf_data, overlay)?;
      if entries.iter().any(|entry| {
        !entry.key.starts_with(types_kv::INTERNAL_KEY_PREFIX)
          && fences.iter().any(|fence| fence.contains(&entry.key))
      }) {
        return Ok(types_kv::Response::new(types_kv::RANGE_FENCED_RESPONSE));
      }
      for entry in entries {
        if !entry.key.starts_with(types_kv::INTERNAL_KEY_PREFIX) {
          record_kv_write(
            batch,
            cf_data,
            overlay,
            data_changes,
            entry.key,
            Some(entry.value),
          );
        }
      }
      Ok(types_kv::Response::none())
    }
    Request::ApplyRange {
      start,
      end,
      clear_range,
      entries,
    } => {
      let fences = read_range_fences(db, cf_data, overlay)?;
      let blocked = entries.iter().any(|entry| {
        !entry.key.starts_with(types_kv::INTERNAL_KEY_PREFIX)
          && fences.iter().any(|fence| fence.contains(&entry.key))
      }) || (clear_range
        && fences
          .iter()
          .any(|fence| types_kv::bounds_overlap(&fence.start, &fence.end, &start, &end)));
      if blocked {
        return Ok(types_kv::Response::new(types_kv::RANGE_FENCED_RESPONSE));
      }
      if clear_range {
        apply_range_delete(db, cf_data, batch, overlay, data_changes, &start, &end)?;
      }
      for entry in entries {
        if !entry.key.starts_with(types_kv::INTERNAL_KEY_PREFIX)
          && types_kv::key_in_bounds(&entry.key, &start, &end)
        {
          record_kv_write(
            batch,
            cf_data,
            overlay,
            data_changes,
            entry.key,
            Some(entry.value),
          );
        }
      }
      Ok(types_kv::Response::none())
    }
    Request::DeleteRange { start, end } => {
      apply_range_delete(db, cf_data, batch, overlay, data_changes, &start, &end)?;
      Ok(types_kv::Response::none())
    }
    Request::FenceRange { id, start, end } => {
      let mut fences = read_range_fences(db, cf_data, overlay)?;
      if !fences.iter().any(|fence| fence.id == id) {
        fences.push(types_kv::RangeFence { id, start, end });
        let encoded = sonic_rs::to_string(&fences)
          .map_err(|err| io::Error::other(format!("encode range fences: {err}")))?;
        record_kv_write(
          batch,
          cf_data,
          overlay,
          data_changes,
          types_kv::RANGE_FENCE_STATE_KEY.to_string(),
          Some(encoded),
        );
      }
      Ok(types_kv::Response::none())
    }
    Request::BeginRangeMigration { range } => {
      if read_sm_value(
        db,
        cf_data,
        overlay,
        &format!("\0__migration_completed/{}", range.id),
      )?
      .is_some()
      {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      }
      if let Some(raw) = read_sm_value(db, cf_data, overlay, types_kv::RANGE_MIGRATION_STATE_KEY)? {
        let current: types_kv::RangeFence = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
        if current != range {
          return Ok(types_kv::Response::new(
            types_kv::MIGRATION_REJECTED_RESPONSE,
          ));
        }
      } else {
        let encoded = sonic_rs::to_string(&range).map_err(io::Error::other)?;
        record_kv_write(
          batch,
          cf_data,
          overlay,
          data_changes,
          types_kv::RANGE_MIGRATION_STATE_KEY.into(),
          Some(encoded),
        );
      }
      Ok(types_kv::Response::none())
    }
    Request::CompleteRangeMigration { id } => {
      if let Some(raw) = read_sm_value(db, cf_data, overlay, types_kv::RANGE_MIGRATION_STATE_KEY)? {
        let range: types_kv::RangeFence = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
        if range.id != id {
          return Ok(types_kv::Response::new(
            types_kv::MIGRATION_REJECTED_RESPONSE,
          ));
        }
        apply_range_delete(
          db,
          cf_data,
          batch,
          overlay,
          data_changes,
          &range.start,
          &range.end,
        )?;
        record_kv_write(
          batch,
          cf_data,
          overlay,
          data_changes,
          types_kv::RANGE_MIGRATION_STATE_KEY.into(),
          None,
        );
      }
      let prefix = types_kv::migration_dirty_prefix(&id);
      let mut dirty_keys = std::collections::BTreeSet::new();
      for item in db.iterator_cf(
        cf_data,
        rocksdb::IteratorMode::From(prefix.as_bytes(), rocksdb::Direction::Forward),
      ) {
        let (key, _) = item.map_err(io::Error::other)?;
        if !key.starts_with(prefix.as_bytes()) {
          break;
        }
        dirty_keys.insert(String::from_utf8(key.into_vec()).map_err(io::Error::other)?);
      }
      dirty_keys.extend(
        overlay
          .keys()
          .filter(|key| key.starts_with(&prefix))
          .cloned(),
      );
      for key in dirty_keys {
        record_kv_write(batch, cf_data, overlay, data_changes, key, None);
      }
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        format!("\0__migration_completed/{id}"),
        Some(String::new()),
      );
      Ok(types_kv::Response::none())
    }
    Request::PrepareRangeImport { range, attempt } => {
      if read_sm_value(
        db,
        cf_data,
        overlay,
        &format!("\0__import_completed/{}", range.id),
      )?
      .is_some()
      {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      }
      if let Some(raw) = read_sm_value(db, cf_data, overlay, types_kv::RANGE_IMPORT_STATE_KEY)? {
        let current: types_kv::RangeImport = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
        if current.range.id != range.id && current.sealed {
          record_kv_write(
            batch,
            cf_data,
            overlay,
            data_changes,
            format!("\0__import_completed/{}", current.range.id),
            Some(String::new()),
          );
        } else {
          if current.range != range || attempt < current.attempt {
            return Ok(types_kv::Response::new(
              types_kv::MIGRATION_REJECTED_RESPONSE,
            ));
          }
          if current.sealed || attempt == current.attempt {
            return Ok(types_kv::Response::new(if current.sealed {
              "sealed"
            } else {
              "copying"
            }));
          }
        }
      }
      apply_range_delete(
        db,
        cf_data,
        batch,
        overlay,
        data_changes,
        &range.start,
        &range.end,
      )?;
      let state = types_kv::RangeImport {
        range,
        attempt,
        next_batch: 0,
        sealed: false,
      };
      let encoded = sonic_rs::to_string(&state).map_err(io::Error::other)?;
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        types_kv::RANGE_IMPORT_STATE_KEY.into(),
        Some(encoded),
      );
      Ok(types_kv::Response::new("copying"))
    }
    Request::ImportMigrationBatch {
      id,
      attempt,
      batch_seq,
      entries,
    } => {
      let Some(raw) = read_sm_value(db, cf_data, overlay, types_kv::RANGE_IMPORT_STATE_KEY)? else {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      };
      let mut state: types_kv::RangeImport = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
      if state.range.id != id
        || state.attempt != attempt
        || state.sealed
        || entries.iter().any(|entry| {
          entry.key.starts_with(types_kv::INTERNAL_KEY_PREFIX) || !state.range.contains(&entry.key)
        })
      {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      }
      if batch_seq < state.next_batch {
        return Ok(types_kv::Response::none());
      }
      if batch_seq != state.next_batch {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      }
      for entry in entries {
        record_kv_write(
          batch,
          cf_data,
          overlay,
          data_changes,
          entry.key,
          entry.value,
        );
      }
      state.next_batch += 1;
      let encoded = sonic_rs::to_string(&state).map_err(io::Error::other)?;
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        types_kv::RANGE_IMPORT_STATE_KEY.into(),
        Some(encoded),
      );
      Ok(types_kv::Response::none())
    }
    Request::SealRangeImport {
      id,
      attempt,
      batches,
    } => {
      let Some(raw) = read_sm_value(db, cf_data, overlay, types_kv::RANGE_IMPORT_STATE_KEY)? else {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      };
      let mut state: types_kv::RangeImport = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
      if state.range.id != id || state.attempt != attempt || state.next_batch != batches {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      }
      state.sealed = true;
      let encoded = sonic_rs::to_string(&state).map_err(io::Error::other)?;
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        types_kv::RANGE_IMPORT_STATE_KEY.into(),
        Some(encoded),
      );
      Ok(types_kv::Response::none())
    }
    Request::ActivateRangeImport { id } => {
      let completed_key = format!("\0__import_completed/{id}");
      if read_sm_value(db, cf_data, overlay, &completed_key)?.is_some() {
        return Ok(types_kv::Response::none());
      }
      let Some(raw) = read_sm_value(db, cf_data, overlay, types_kv::RANGE_IMPORT_STATE_KEY)? else {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      };
      let state: types_kv::RangeImport = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
      if state.range.id != id || !state.sealed {
        return Ok(types_kv::Response::new(
          types_kv::MIGRATION_REJECTED_RESPONSE,
        ));
      }
      let mut remaining = Vec::new();
      for fence in read_range_fences(db, cf_data, overlay)? {
        if !types_kv::bounds_overlap(
          &fence.start,
          &fence.end,
          &state.range.start,
          &state.range.end,
        ) {
          remaining.push(fence);
          continue;
        }
        if let Some(start) = &state.range.start
          && fence.start.as_ref().is_none_or(|value| value < start)
        {
          remaining.push(types_kv::RangeFence {
            id: fence.id.clone(),
            start: fence.start.clone(),
            end: Some(start.clone()),
          });
        }
        if let Some(end) = &state.range.end
          && fence.end.as_ref().is_none_or(|value| value > end)
        {
          remaining.push(types_kv::RangeFence {
            id: fence.id,
            start: Some(end.clone()),
            end: fence.end,
          });
        }
      }
      let encoded = sonic_rs::to_string(&remaining).map_err(io::Error::other)?;
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        types_kv::RANGE_FENCE_STATE_KEY.into(),
        Some(encoded),
      );
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        types_kv::RANGE_IMPORT_STATE_KEY.into(),
        None,
      );
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        completed_key,
        Some(String::new()),
      );
      Ok(types_kv::Response::none())
    }
    Request::ShardTopologyCas {
      expected_version,
      data,
    } => {
      let current_version =
        read_sm_value(db, cf_data, overlay, types_kv::SHARD_TOPOLOGY_VERSION_KEY)?
          .map(|raw| {
            raw
              .parse::<u64>()
              .map_err(|err| io::Error::other(format!("invalid topology version {raw}: {err}")))
          })
          .transpose()?
          .unwrap_or(0);
      if current_version != expected_version {
        return Ok(types_kv::Response::none());
      }
      let Some(next_version) = current_version.checked_add(1) else {
        return Ok(types_kv::Response::none());
      };
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        types_kv::SHARD_TOPOLOGY_KEY.to_string(),
        Some(data),
      );
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        types_kv::SHARD_TOPOLOGY_VERSION_KEY.to_string(),
        Some(next_version.to_string()),
      );
      Ok(types_kv::Response::new(next_version.to_string()))
    }
    Request::MetadataUpdate { cluster_id, update } => {
      let key = crate::metadata::record_key(&cluster_id);
      let previous = read_sm_value(db, cf_data, overlay, &key)?;
      let Ok(record) = crate::metadata::next_record(&cluster_id, previous.as_deref(), update)
      else {
        return Ok(types_kv::Response::none());
      };
      let encoded = sonic_rs::to_string(&record).map_err(io::Error::other)?;
      record_kv_write(
        batch,
        cf_data,
        overlay,
        data_changes,
        key,
        Some(encoded.clone()),
      );
      Ok(types_kv::Response::new(encoded))
    }
    Request::Task(_) => Err(io::Error::other("task command must go through task branch")),
  }
}

/// Snapshot file format: metadata + data stored together
#[derive(Serialize, Deserialize)]
struct SnapshotFile {
  meta: SnapshotMetaOf<TypeConfig>,
  /// Local file-generation id. OpenRaft 0.10 keeps transfer ids out of
  /// `SnapshotMeta`, so persistence owns the id it needs for file ordering.
  #[serde(default)]
  file_id: String,
  data: Vec<(Vec<u8>, Vec<u8>)>,
}

fn snapshot_is_newer(candidate: &SnapshotFile, current: &SnapshotFile) -> bool {
  match (&candidate.meta.last_log_id, &current.meta.last_log_id) {
    (Some(candidate_log), Some(current_log)) => {
      candidate_log > current_log
        || (candidate_log == current_log && candidate.file_id > current.file_id)
    }
    (Some(_), None) => true,
    (None, Some(_)) => false,
    (None, None) => candidate.file_id > current.file_id,
  }
}

fn is_snapshot_candidate(path: &Path) -> bool {
  if !path.is_file() {
    return false;
  }

  path
    .file_name()
    .and_then(|name| name.to_str())
    .is_some_and(|name| !name.ends_with(SNAPSHOT_TMP_SUFFIX))
}

fn read_snapshot_file(path: &Path) -> Result<SnapshotFile, io::Error> {
  let file_bytes = fs::read(path)?;
  let mut snapshot_file: SnapshotFile = if file_bytes.starts_with(ZSTD_FRAME_MAGIC) {
    let decoded = zstd::stream::decode_all(file_bytes.as_slice())?;
    deserialize_io(&decoded)
  } else {
    // Snapshots written before local compression was enabled are raw JSON.
    deserialize_io(&file_bytes)
  }?;

  // Files written before OpenRaft 0.10 kept their id inside SnapshotMeta.
  // The compatibility deserializer now ignores that field, so recover a
  // stable local id from the file name instead.
  if snapshot_file.file_id.is_empty() {
    snapshot_file.file_id = path
      .file_name()
      .map(|name| name.to_string_lossy().into_owned())
      .unwrap_or_else(|| path.to_string_lossy().into_owned());
  }

  Ok(snapshot_file)
}

fn read_latest_snapshot_file(snapshot_dir: &Path) -> Result<Option<SnapshotFile>, io::Error> {
  let mut candidates = Vec::new();
  for entry in fs::read_dir(snapshot_dir)? {
    let path = entry?.path();
    if is_snapshot_candidate(&path) {
      candidates.push(path);
    }
  }

  // Reading + JSON-decoding each multi-megabyte snapshot file dominates
  // here; parse the candidates on the rayon pool and keep the newest.
  // `snapshot_is_newer` is a total order, so the reduction result does not
  // depend on rayon's split order.
  Ok(
    candidates
      .into_par_iter()
      .filter_map(|path| match read_snapshot_file(&path) {
        Ok(snapshot_file) => Some(snapshot_file),
        Err(err) => {
          tracing::warn!(
            path = %path.display(),
            error = ?err,
            "skip unreadable persisted rocksdb snapshot"
          );
          None
        }
      })
      .reduce_with(|current, candidate| {
        if snapshot_is_newer(&candidate, &current) {
          candidate
        } else {
          current
        }
      }),
  )
}

pub(crate) fn read_latest_snapshot_meta(
  snapshot_dir: &Path,
) -> Result<Option<SnapshotMetaOf<TypeConfig>>, io::Error> {
  Ok(read_latest_snapshot_file(snapshot_dir)?.map(|snapshot| snapshot.meta))
}

fn sync_dir(path: &Path) -> Result<(), io::Error> {
  match File::open(path) {
    Ok(dir) => dir.sync_all(),
    Err(err) if err.kind() == io::ErrorKind::PermissionDenied => Ok(()),
    Err(err) => Err(err),
  }
}

/// File name for a snapshot: monotonically increasing epoch prefix plus the
/// file-generation id, so creation order is visible in the name and two concurrent
/// builds can never target the same path.
fn snapshot_file_name(epoch: u64, file_id: &str) -> String {
  format!("{SNAPSHOT_EPOCH_PREFIX}{epoch:010}-{file_id}")
}

fn new_snapshot_file_id(meta: &SnapshotMetaOf<TypeConfig>) -> String {
  let snapshot_uuid = uuid::Uuid::now_v7();
  match &meta.last_log_id {
    Some(last) => format!(
      "{}-{}-{}",
      last.committed_leader_id(),
      last.index(),
      snapshot_uuid
    ),
    None => format!("--{snapshot_uuid}"),
  }
}

fn parse_snapshot_epoch(name: &str) -> Option<u64> {
  name
    .strip_prefix(SNAPSHOT_EPOCH_PREFIX)?
    .split('-')
    .next()?
    .parse()
    .ok()
}

/// First epoch this process should use: one past the highest epoch found in
/// the snapshot directory. Legacy files without an epoch prefix count as 0.
fn next_snapshot_epoch(snapshot_dir: &Path) -> Result<u64, io::Error> {
  let mut max_epoch = 0u64;
  for entry in fs::read_dir(snapshot_dir)? {
    let entry = entry?;
    if let Some(epoch) = entry.file_name().to_str().and_then(parse_snapshot_epoch) {
      max_epoch = max_epoch.max(epoch);
    }
  }
  Ok(max_epoch + 1)
}

/// Delete all but the newest `keep` snapshot files, plus stale tmp files
/// left behind by crashed writers. Newness is (epoch, file name): epochs are
/// monotonic across process restarts and the file id embeds a
/// time-ordered UUID v7, so lexicographic name order is creation order
/// within an epoch. Legacy un-prefixed files sort as epoch 0 and age out
/// first.
fn prune_old_snapshots(snapshot_dir: &Path, keep: usize) -> Result<(), io::Error> {
  let own_tmp_marker = format!(".{}{}", std::process::id(), SNAPSHOT_TMP_SUFFIX);
  let mut candidates: Vec<(u64, String, PathBuf)> = Vec::new();
  for entry in fs::read_dir(snapshot_dir)? {
    let entry = entry?;
    let path = entry.path();
    let Some(name) = path
      .file_name()
      .and_then(|n| n.to_str())
      .map(str::to_string)
    else {
      continue;
    };
    if name.ends_with(SNAPSHOT_TMP_SUFFIX) {
      // Tmp names embed the writer's pid; one from another pid is a
      // leftover from a crash mid-write.
      if !name.ends_with(&own_tmp_marker) {
        let _ = fs::remove_file(&path);
      }
      continue;
    }
    if !path.is_file() {
      continue;
    }
    candidates.push((parse_snapshot_epoch(&name).unwrap_or(0), name, path));
  }

  if candidates.len() <= keep {
    return Ok(());
  }
  candidates.sort_by(|a, b| (b.0, &b.1).cmp(&(a.0, &a.1)));
  for (_, name, path) in candidates.into_iter().skip(keep) {
    match fs::remove_file(&path) {
      Ok(()) => tracing::debug!(snapshot = %name, "pruned old rocksdb snapshot file"),
      Err(err) => {
        tracing::warn!(snapshot = %name, error = ?err, "failed to prune old rocksdb snapshot file")
      }
    }
  }
  sync_dir(snapshot_dir)
}

fn write_snapshot_file(
  snapshot_dir: &Path,
  snapshot_file_name: &str,
  snapshot_file: &SnapshotFile,
) -> Result<u64, io::Error> {
  fs::create_dir_all(snapshot_dir)?;

  let snapshot_path = snapshot_dir.join(snapshot_file_name);
  let tmp_path = snapshot_dir.join(format!(
    "{snapshot_file_name}.{}{}",
    std::process::id(),
    SNAPSHOT_TMP_SUFFIX
  ));
  let file_bytes = serialize_io(snapshot_file)?;
  let file = File::create(&tmp_path)?;
  let mut encoder = zstd::stream::write::Encoder::new(file, SNAPSHOT_ZSTD_LEVEL)?;
  encoder.write_all(&file_bytes)?;
  let file = encoder.finish()?;
  file.sync_all()?;
  let persisted_size = file.metadata()?.len();

  fs::rename(&tmp_path, &snapshot_path)?;
  sync_dir(snapshot_dir)?;

  Ok(persisted_size)
}

fn read_last_applied_log(db: &DB) -> Result<Option<LogIdOf<TypeConfig>>, io::Error> {
  let cf = db
    .cf_handle(SM_META_CF)
    .ok_or_else(|| io::Error::other(format!("column family `{SM_META_CF}` not found")))?;

  db.get_cf(cf, LAST_APPLIED_LOG_KEY)
    .map_err(|e| io::Error::other(e.to_string()))?
    .map(|bytes| deserialize_io(&bytes))
    .transpose()
}

fn restore_snapshot_to_db(db: &DB, snapshot_file: &SnapshotFile) -> Result<(), io::Error> {
  let cf_data = db
    .cf_handle(SM_DATA_CF)
    .ok_or_else(|| io::Error::other(format!("column family `{SM_DATA_CF}` not found")))?;
  let cf_meta = db
    .cf_handle(SM_META_CF)
    .ok_or_else(|| io::Error::other(format!("column family `{SM_META_CF}` not found")))?;

  let last_applied_bytes = snapshot_file
    .meta
    .last_log_id
    .as_ref()
    .map(serialize_io)
    .transpose()?;
  let last_membership_bytes = serialize_io(&snapshot_file.meta.last_membership)?;

  let mut batch = rocksdb::WriteBatch::default();
  let iter = db.iterator_cf(cf_data, rocksdb::IteratorMode::Start);
  for item in iter {
    let (key, _) = item.map_err(|e| io::Error::other(e.to_string()))?;
    batch.delete_cf(cf_data, &key);
  }

  for (key, value) in &snapshot_file.data {
    batch.put_cf(cf_data, key, value);
  }

  if let Some(bytes) = last_applied_bytes {
    batch.put_cf(cf_meta, LAST_APPLIED_LOG_KEY, bytes);
  } else {
    batch.delete_cf(cf_meta, LAST_APPLIED_LOG_KEY);
  }
  batch.put_cf(cf_meta, LAST_MEMBERSHIP_KEY, last_membership_bytes);

  write_batch_sync(db, batch)
}

async fn recover_from_latest_snapshot_if_newer(
  db: Arc<DB>,
  snapshot_dir: &Path,
) -> Result<(), io::Error> {
  let Some(snapshot_file) = read_latest_snapshot_file(snapshot_dir)? else {
    return Ok(());
  };

  let current_last_applied = read_last_applied_log(&db)?;
  if snapshot_file.meta.last_log_id <= current_last_applied {
    return Ok(());
  }

  let snapshot_file_id = snapshot_file.file_id.clone();
  let snapshot_last_log_id = snapshot_file.meta.last_log_id.clone();

  TypeConfig::spawn_blocking(move || restore_snapshot_to_db(&db, &snapshot_file)).await??;

  tracing::info!(
    snapshot_file_id,
    ?snapshot_last_log_id,
    ?current_last_applied,
    "restored rocksdb state machine from persisted snapshot"
  );

  Ok(())
}

impl RaftSnapshotBuilder<TypeConfig> for RocksStateMachine {
  type SnapshotData = Cursor<Vec<u8>>;

  #[tracing::instrument(level = "trace", skip(self))]
  async fn build_snapshot(
    &mut self,
  ) -> Result<SnapshotOf<TypeConfig, Self::SnapshotData>, io::Error> {
    let _timer = OperationTimer::start("rocksdb_snapshot_build_duration_seconds");
    let state_machine = self.clone();
    let (last_applied_log, last_membership) =
      background::bulk(move || state_machine.get_meta()).await??;

    let meta = SnapshotMetaOf::<TypeConfig> {
      last_log_id: last_applied_log,
      last_membership,
    };

    // UUID v7 is time-ordered, so the lexicographic file_id tiebreaker in
    // `snapshot_is_newer` follows creation order.
    let file_id = new_snapshot_file_id(&meta);

    // Use RocksDB snapshot for consistent point-in-time view. Collecting,
    // serializing, and persisting the snapshot are all CPU/IO heavy, so run
    // the whole pipeline off the async runtime.
    let db = self.db.clone();
    let snapshot_dir = self.snapshot_dir.clone();
    let meta_for_file = meta.clone();
    let epoch = self.snapshot_epoch.fetch_add(1, Ordering::SeqCst);
    let file_name = snapshot_file_name(epoch, &file_id);

    let (data_bytes, persisted_size) =
      background::bulk(move || -> Result<(Vec<u8>, u64), io::Error> {
        let snapshot = db.snapshot();
        let cf_data = db
          .cf_handle(SM_DATA_CF)
          .expect("column family `sm_data` not found");

        let mut snapshot_data = Vec::new();
        let iter = snapshot.iterator_cf(cf_data, rocksdb::IteratorMode::Start);

        for item in iter {
          let (key, value) = item.map_err(|e| io::Error::other(e.to_string()))?;
          snapshot_data.push((key.to_vec(), value.to_vec()));
        }

        // Serialize both metadata and data together
        let snapshot_file = SnapshotFile {
          meta: meta_for_file,
          file_id,
          data: snapshot_data,
        };
        let persisted_size = write_snapshot_file(&snapshot_dir, &file_name, &snapshot_file)?;
        prune_old_snapshots(&snapshot_dir, SNAPSHOT_RETAIN_COUNT)?;

        // Return snapshot with data-only for backward compatibility with the data field
        Ok((serialize_io(&snapshot_file.data)?, persisted_size))
      })
      .await??;

    metrics::histogram!("rocksdb_snapshot_size_bytes", "kind" => "wire")
      .record(data_bytes.len() as f64);
    metrics::histogram!("rocksdb_snapshot_size_bytes", "kind" => "persisted")
      .record(persisted_size as f64);

    Ok(SnapshotOf::<TypeConfig, Self::SnapshotData> {
      meta,
      snapshot: Cursor::new(data_bytes),
    })
  }
}

impl RaftStateMachine<TypeConfig> for RocksStateMachine {
  type SnapshotData = Cursor<Vec<u8>>;

  type SnapshotBuilder = Self;

  async fn applied_state(
    &mut self,
  ) -> Result<(Option<LogIdOf<TypeConfig>>, StoredMembershipOf<TypeConfig>), io::Error> {
    self.get_meta().map_err(|e| io::Error::other(e.to_string()))
  }

  async fn apply<Strm>(&mut self, mut entries: Strm) -> Result<(), io::Error>
  where
    Strm: Stream<Item = Result<EntryResponder<TypeConfig>, io::Error>> + Unpin + OptionalSend,
  {
    let _timer = OperationTimer::start("rocksdb_sm_apply_duration_seconds");
    let mut pending_entries = Vec::new();
    while let Some(entry) = entries.try_next().await? {
      pending_entries.push(entry);
      if pending_entries.len() % 64 == 0 {
        tokio::task::yield_now().await;
      }
    }
    let class = if pending_entries.len() > 1
      || pending_entries.iter().any(
        |(entry, _)| matches!(&entry.payload, EntryPayload::Normal(request) if request.is_bulk()),
      ) {
      WorkClass::Bulk
    } else {
      WorkClass::Foreground
    };
    let data_map = self.data.clone();
    let db = self.db.clone();
    background::run(class, move || -> io::Result<()> {
      let mut data_changes = Vec::new();
      let mut last_applied_log = None;
      let mut last_membership: Option<StoredMembershipOf<TypeConfig>> = None;
      let mut responses = Vec::new();
      let cf_data = db
        .cf_handle(SM_DATA_CF)
        .ok_or_else(|| io::Error::other(format!("column family `{SM_DATA_CF}` not found")))?;
      let cf_meta = db
        .cf_handle(SM_META_CF)
        .ok_or_else(|| io::Error::other(format!("column family `{SM_META_CF}` not found")))?;
      let mut batch = rocksdb::WriteBatch::default();
      // Reads issued while applying task commands must observe writes from
      // earlier entries in this SAME batch: replicas chunk the entry stream
      // differently, so relying on the flushed DB alone would make replicas
      // diverge. The overlay holds this batch's pending writes.
      let mut overlay: HashMap<String, Option<String>> = HashMap::new();
      let mut schedule_event = false;

      for (entry, responder) in pending_entries {
        tracing::debug!(%entry.log_id, "replicate to sm");

        last_applied_log = Some(entry.log_id());

        let response = match entry.payload {
          EntryPayload::Blank => types_kv::Response::none(),
          EntryPayload::Normal(req) => match req {
            types_kv::Request::Task(task_cmd) => {
              schedule_event |= tasks::is_schedule_event(&task_cmd);
              let mut read = |key: &str| -> Result<Option<String>, String> {
                if let Some(pending) = overlay.get(key) {
                  return Ok(pending.clone());
                }
                db.get_cf(cf_data, key.as_bytes())
                  .map_err(|err| err.to_string())?
                  .map(|bytes| String::from_utf8(bytes).map_err(|err| err.to_string()))
                  .transpose()
              };
              let (mutations, response) =
                tasks::apply_task_command(&mut read, task_cmd).map_err(io::Error::other)?;
              for mutation in mutations {
                match mutation.value {
                  Some(value) => {
                    batch.put_cf(cf_data, mutation.key.as_bytes(), value.as_bytes());
                    overlay.insert(mutation.key.clone(), Some(value.clone()));
                    data_changes.push(DataChange::Set {
                      key: mutation.key,
                      value,
                    });
                  }
                  None => {
                    batch.delete_cf(cf_data, mutation.key.as_bytes());
                    overlay.insert(mutation.key.clone(), None);
                    data_changes.push(DataChange::Delete { key: mutation.key });
                  }
                }
              }
              response
            }
            other => apply_kv_write_request(
              &db,
              cf_data,
              &mut batch,
              &mut overlay,
              &mut data_changes,
              other,
              responder.is_some(),
            )?,
          },
          EntryPayload::Membership(ref mem) => {
            last_membership = Some(StoredMembershipOf::<TypeConfig>::new(
              Some(entry.log_id),
              mem.clone(),
            ));
            types_kv::Response::none()
          }
        };

        if let Some(responder) = responder {
          responses.push((responder, response));
        }
      }

      if let Some(ref log_id) = last_applied_log {
        batch.put_cf(cf_meta, LAST_APPLIED_LOG_KEY, serialize_io(log_id)?);
      }

      if let Some(ref membership) = last_membership {
        batch.put_cf(cf_meta, LAST_MEMBERSHIP_KEY, serialize_io(membership)?);
      }

      write_batch_sync(&db, batch)?;

      if !data_changes.is_empty() {
        let mut data = data_map.blocking_write();
        apply_memory_changes(&mut data, data_changes);
      }

      // Only send responses after successful write
      for (responder, response) in responses {
        responder.send(response);
      }

      // The apply feed is the authoritative change stream for schedulable
      // work: wake the local scheduler after the batch is durable. On
      // followers (no scheduler subscribed) this is a no-op.
      if schedule_event {
        tasks::events::notify_schedule();
      }

      Ok(())
    })
    .await?
  }

  async fn get_snapshot_builder(&mut self) -> Self::SnapshotBuilder {
    self.clone()
  }

  async fn install_snapshot(
    &mut self,
    meta: &SnapshotMetaOf<TypeConfig>,
    snapshot: Self::SnapshotData,
  ) -> Result<(), io::Error> {
    let _timer = OperationTimer::start("rocksdb_snapshot_install_duration_seconds");
    metrics::histogram!("rocksdb_snapshot_size_bytes", "kind" => "wire")
      .record(snapshot.get_ref().len() as f64);
    tracing::info!(
      { snapshot_size = snapshot.get_ref().len() },
      "decoding snapshot for installation"
    );

    // Deserializing, rebuilding the in-memory map, restoring RocksDB, and
    // persisting the snapshot file are all CPU/IO heavy for large snapshots,
    // so run the whole pipeline off the async runtime.
    let db = self.db.clone();
    let snapshot_dir = self.snapshot_dir.clone();
    let meta_for_file = meta.clone();
    let file_id = new_snapshot_file_id(meta);
    let epoch = self.snapshot_epoch.fetch_add(1, Ordering::SeqCst);

    let installed_data = self.data.clone();
    background::bulk(move || -> Result<(), io::Error> {
      let snapshot_data: Vec<(Vec<u8>, Vec<u8>)> = deserialize_io(snapshot.get_ref())?;
      let data_map = snapshot_data_to_map(&snapshot_data)?;
      let snapshot_file = SnapshotFile {
        meta: meta_for_file,
        file_id,
        data: snapshot_data,
      };

      restore_snapshot_to_db(&db, &snapshot_file)?;
      let file_name = snapshot_file_name(epoch, &snapshot_file.file_id);
      let persisted_size = write_snapshot_file(&snapshot_dir, &file_name, &snapshot_file)?;
      metrics::histogram!("rocksdb_snapshot_size_bytes", "kind" => "persisted")
        .record(persisted_size as f64);
      prune_old_snapshots(&snapshot_dir, SNAPSHOT_RETAIN_COUNT)?;
      *installed_data.blocking_write() = data_map;
      Ok(())
    })
    .await??;

    Ok(())
  }

  async fn get_current_snapshot(
    &mut self,
  ) -> Result<Option<SnapshotOf<TypeConfig, Self::SnapshotData>>, io::Error> {
    // Reading and re-serializing persisted snapshots is blocking file IO plus
    // CPU-heavy JSON work; keep it off the async runtime.
    let snapshot_dir = self.snapshot_dir.clone();
    let snapshot = background::bulk(
      move || -> Result<Option<(SnapshotMetaOf<TypeConfig>, Vec<u8>)>, io::Error> {
        let Some(snapshot_file) = read_latest_snapshot_file(&snapshot_dir)? else {
          return Ok(None);
        };

        // Serialize data for snapshot field
        let data_bytes = serialize_io(&snapshot_file.data)?;
        Ok(Some((snapshot_file.meta, data_bytes)))
      },
    )
    .await??;

    Ok(snapshot.map(
      |(meta, data_bytes)| SnapshotOf::<TypeConfig, Self::SnapshotData> {
        meta,
        snapshot: Cursor::new(data_bytes),
      },
    ))
  }
}
