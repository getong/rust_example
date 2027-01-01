use types_kv::{MIGRATION_SEGMENTS_KEY, MigrationEntry, RangeFence, Request};

use super::*;
use crate::browser_protocol::{MigrationRole, MigrationSegment, SegmentState};

async fn segments(machine: &RocksStateMachine) -> Vec<MigrationSegment> {
  let raw = machine
    .data
    .read()
    .await
    .get(MIGRATION_SEGMENTS_KEY)
    .cloned()
    .unwrap();
  assert_both_views(machine, MIGRATION_SEGMENTS_KEY, Some(&raw)).await;
  sonic_rs::from_str(&raw).unwrap()
}

fn entry(key: &str, value: Option<&str>) -> MigrationEntry {
  MigrationEntry {
    key: key.into(),
    value: value.map(str::to_owned),
  }
}

#[tokio::test]
async fn segments_keep_verification_after_cleanup_snapshot_and_restart() {
  let source_dir = tempfile::tempdir().unwrap();
  let target_dir = tempfile::tempdir().unwrap();
  let range = RangeFence {
    id: "mig-audit".into(),
    start: None,
    end: Some("z".into()),
  };
  let source_verification;
  {
    let (_log, mut machine) = rocksstore_crud::new::<TypeConfig, _>(source_dir.path())
      .await
      .unwrap();
    apply_reqs(
      &mut machine,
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
        Request::Set {
          key: "c".into(),
          value: "removed".into(),
        },
        Request::Set {
          key: "z".into(),
          value: "outside".into(),
        },
        Request::BeginRangeMigration {
          range: range.clone(),
        },
        Request::Set {
          key: "b".into(),
          value: "new".into(),
        },
        Request::Delete { key: "c".into() },
        Request::Set {
          key: "a".into(),
          value: "added".into(),
        },
        Request::FenceRange {
          id: range.id.clone(),
          start: range.start.clone(),
          end: range.end.clone(),
        },
      ],
    )
    .await;
    let audit = segments(&machine).await;
    assert_eq!(audit[0].state, SegmentState::Fenced);
    source_verification = audit[0].verification.clone();
    let verification = source_verification.as_ref().unwrap();
    assert_eq!(verification.rows, 3);
    assert_eq!(verification.bytes, 15);
    assert_eq!(verification.sha256.len(), 64);
    apply_reqs(
      &mut machine,
      20,
      vec![Request::CompleteRangeMigration {
        id: range.id.clone(),
      }],
    )
    .await;
    assert_both_views(&machine, "b", None).await;
    assert_both_views(&machine, "", None).await;
    assert_both_views(&machine, "z", Some("outside")).await;
    let audit = segments(&machine).await;
    assert_eq!(audit[0].state, SegmentState::Deleted);
    assert_eq!(audit[0].verification, source_verification);
    let _snapshot = machine.build_snapshot().await.unwrap();
  }
  let (_source_log, source) = rocksstore_crud::new::<TypeConfig, _>(source_dir.path())
    .await
    .unwrap();
  assert_eq!(segments(&source).await[0].state, SegmentState::Deleted);
  let target_verification;
  {
    let (_log, mut machine) = rocksstore_crud::new::<TypeConfig, _>(target_dir.path())
      .await
      .unwrap();
    let batch = Request::ImportMigrationBatch {
      id: range.id.clone(),
      attempt: 1,
      batch_seq: 0,
      entries: vec![
        entry("", Some("empty")),
        entry("b", Some("old")),
        entry("c", Some("removed")),
      ],
    };
    apply_reqs(
      &mut machine,
      1,
      vec![
        Request::PrepareRangeImport {
          range: range.clone(),
          attempt: 1,
        },
        batch.clone(),
        batch,
        Request::ImportMigrationBatch {
          id: range.id.clone(),
          attempt: 1,
          batch_seq: 2,
          entries: vec![entry("missing-sequence", Some("bad"))],
        },
        Request::ImportMigrationBatch {
          id: range.id.clone(),
          attempt: 0,
          batch_seq: 1,
          entries: vec![entry("stale-attempt", Some("bad"))],
        },
        Request::ImportMigrationBatch {
          id: range.id.clone(),
          attempt: 1,
          batch_seq: 1,
          entries: vec![
            entry("b", Some("new")),
            entry("c", None),
            entry("a", Some("added")),
          ],
        },
        Request::SealRangeImport {
          id: range.id.clone(),
          attempt: 1,
          batches: 2,
        },
      ],
    )
    .await;
    let audit = segments(&machine).await;
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].state, SegmentState::Sealed);
    assert_eq!(
      (audit[0].batches, audit[0].upserts, audit[0].deletes),
      (2, 5, 1)
    );
    assert_eq!(audit[0].verification, source_verification);
    target_verification = audit[0].verification.clone();
    let snapshot = machine.build_snapshot().await.unwrap();
    let replica_dir = tempfile::tempdir().unwrap();
    let (_replica_log, mut replica) = rocksstore_crud::new::<TypeConfig, _>(replica_dir.path())
      .await
      .unwrap();
    replica
      .install_snapshot(&snapshot.meta, snapshot.snapshot)
      .await
      .unwrap();
    assert_eq!(segments(&replica).await, audit);
    apply_reqs(
      &mut machine,
      20,
      vec![
        Request::ActivateRangeImport {
          id: range.id.clone(),
        },
        Request::ActivateRangeImport {
          id: range.id.clone(),
        },
        Request::Set {
          key: "b".into(),
          value: "changed after activation".into(),
        },
        Request::SealRangeImport {
          id: range.id.clone(),
          attempt: 1,
          batches: 2,
        },
      ],
    )
    .await;
  }
  let (_target_log, target) = rocksstore_crud::new::<TypeConfig, _>(target_dir.path())
    .await
    .unwrap();
  let audit = segments(&target).await;
  assert_eq!(audit[0].state, SegmentState::Completed);
  assert_eq!(audit[0].verification, target_verification);
  assert_both_views(&target, "b", Some("changed after activation")).await;
}

#[tokio::test]
async fn migration_segments_reset_on_new_attempt_and_retain_only_bounded_terminal_history() {
  let directory = tempfile::tempdir().unwrap();
  let (_log, mut machine) = rocksstore_crud::new::<TypeConfig, _>(directory.path())
    .await
    .unwrap();
  let range = RangeFence {
    id: "retry".into(),
    start: None,
    end: None,
  };
  apply_reqs(
    &mut machine,
    1,
    vec![
      Request::PrepareRangeImport {
        range: range.clone(),
        attempt: 1,
      },
      Request::ImportMigrationBatch {
        id: range.id.clone(),
        attempt: 1,
        batch_seq: 0,
        entries: vec![entry("old", Some("data"))],
      },
      Request::PrepareRangeImport {
        range: range.clone(),
        attempt: 2,
      },
      Request::PrepareRangeImport {
        range: range.clone(),
        attempt: 2,
      },
      Request::ImportMigrationBatch {
        id: range.id.clone(),
        attempt: 1,
        batch_seq: 1,
        entries: vec![entry("old", Some("late"))],
      },
    ],
  )
  .await;
  let audit = segments(&machine).await;
  assert_eq!(audit[0].attempt, Some(2));
  assert_eq!(
    (audit[0].batches, audit[0].upserts, audit[0].deletes),
    (0, 0, 0)
  );
  assert_eq!(audit[0].state, SegmentState::Importing);
  assert_both_views(&machine, "old", None).await;
  for index in 0 .. 70 {
    let range = RangeFence {
      id: format!("history-{index}"),
      start: Some("a".into()),
      end: Some("b".into()),
    };
    apply_reqs(
      &mut machine,
      100 + index * 3,
      vec![
        Request::BeginRangeMigration {
          range: range.clone(),
        },
        Request::FenceRange {
          id: range.id.clone(),
          start: range.start,
          end: range.end,
        },
        Request::CompleteRangeMigration { id: range.id },
      ],
    )
    .await;
  }
  let audit = segments(&machine).await;
  assert_eq!(audit.len(), 64);
  assert_eq!(audit[0].migration_id, "retry");
  assert_eq!(audit[0].role, MigrationRole::Target);
  assert_eq!(audit.last().unwrap().migration_id, "history-69");
  assert!(!audit.iter().any(|item| item.migration_id == "history-0"));
}
