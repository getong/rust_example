use std::{
  collections::{BTreeMap, HashMap},
  io,
};

use rocksdb::DB;
use sha2::{Digest, Sha256};

use super::{DataChange, read_sm_value, record_kv_write};
use crate::{
  browser_protocol::{MigrationRole, MigrationSegment, RangeVerification, SegmentState},
  types_kv::{self, MIGRATION_SEGMENTS_KEY, RangeFence, RangeImport, Request},
};

const HISTORY_LIMIT: usize = 64;

pub(super) enum Event {
  Begin(RangeFence),
  Verify {
    id: String,
    role: MigrationRole,
  },
  Complete(String),
  Prepare,
  Import {
    id: String,
    attempt: u64,
    sequence: u64,
    upserts: u64,
    deletes: u64,
  },
  Activate(String),
  None,
}

impl Event {
  pub(super) fn from_request(request: &Request) -> Self {
    match request {
      Request::BeginRangeMigration { range } => Self::Begin(range.clone()),
      Request::FenceRange { id, .. } => Self::Verify {
        id: id.clone(),
        role: MigrationRole::Source,
      },
      Request::CompleteRangeMigration { id } => Self::Complete(id.clone()),
      Request::PrepareRangeImport { .. } => Self::Prepare,
      Request::ImportMigrationBatch {
        id,
        attempt,
        batch_seq,
        entries,
      } => Self::Import {
        id: id.clone(),
        attempt: *attempt,
        sequence: *batch_seq,
        upserts: entries.iter().filter(|entry| entry.value.is_some()).count() as u64,
        deletes: entries.iter().filter(|entry| entry.value.is_none()).count() as u64,
      },
      Request::SealRangeImport { id, .. } => Self::Verify {
        id: id.clone(),
        role: MigrationRole::Target,
      },
      Request::ActivateRangeImport { id } => Self::Activate(id.clone()),
      _ => Self::None,
    }
  }
}

fn segment(range: RangeFence, role: MigrationRole, state: SegmentState) -> MigrationSegment {
  MigrationSegment {
    migration_id: range.id,
    role,
    start: range.start,
    end: range.end,
    state,
    attempt: None,
    batches: 0,
    upserts: 0,
    deletes: 0,
    verification: None,
  }
}

pub(super) fn record(
  db: &DB,
  cf: &impl rocksdb::AsColumnFamilyRef,
  batch: &mut rocksdb::WriteBatch,
  overlay: &mut HashMap<String, Option<String>>,
  changes: &mut Vec<DataChange>,
  event: Event,
) -> io::Result<()> {
  if matches!(event, Event::None) {
    return Ok(());
  }
  let mut segments: Vec<MigrationSegment> = read_sm_value(db, cf, overlay, MIGRATION_SEGMENTS_KEY)?
    .map(|raw| sonic_rs::from_str(&raw).map_err(io::Error::other))
    .transpose()?
    .unwrap_or_default();
  match event {
    Event::Begin(range) => {
      if segments
        .iter()
        .any(|item| item.migration_id == range.id && item.role == MigrationRole::Source)
      {
        return Ok(());
      }
      segments.push(segment(
        range,
        MigrationRole::Source,
        SegmentState::Migrating,
      ));
    }
    Event::Prepare => {
      let Some(raw) = read_sm_value(db, cf, overlay, types_kv::RANGE_IMPORT_STATE_KEY)? else {
        return Ok(());
      };
      let state: RangeImport = sonic_rs::from_str(&raw).map_err(io::Error::other)?;
      let existing = segments
        .iter()
        .position(|item| item.migration_id == state.range.id && item.role == MigrationRole::Target);
      if existing.is_some_and(|index| segments[index].attempt == Some(state.attempt)) {
        return Ok(());
      }
      for previous in &mut segments {
        if previous.role == MigrationRole::Target && previous.state == SegmentState::Sealed {
          previous.state = SegmentState::Completed;
        }
      }
      let mut incoming = segment(
        state.range,
        MigrationRole::Target,
        if state.sealed {
          SegmentState::Sealed
        } else {
          SegmentState::Importing
        },
      );
      incoming.attempt = Some(state.attempt);
      incoming.batches = state.next_batch;
      if let Some(index) = existing {
        segments[index] = incoming;
      } else {
        segments.push(incoming);
      }
    }
    Event::Import {
      id,
      attempt,
      sequence,
      upserts,
      deletes,
    } => {
      let Some(item) = segments
        .iter_mut()
        .find(|item| item.migration_id == id && item.role == MigrationRole::Target)
      else {
        return Ok(());
      };
      if item.attempt != Some(attempt) || item.batches != sequence {
        return Ok(());
      }
      item.batches += 1;
      item.upserts = item.upserts.saturating_add(upserts);
      item.deletes = item.deletes.saturating_add(deletes);
    }
    Event::Verify { id, role } => {
      let Some(item) = segments
        .iter_mut()
        .find(|item| item.migration_id == id && item.role == role)
      else {
        return Ok(());
      };
      if matches!(item.state, SegmentState::Completed | SegmentState::Deleted) {
        return Ok(());
      }
      if item.verification.is_none() {
        item.verification = Some(verify_range(db, cf, overlay, &item.start, &item.end)?);
      }
      item.state = if role == MigrationRole::Source {
        SegmentState::Fenced
      } else {
        SegmentState::Sealed
      };
    }
    Event::Complete(id) => {
      let Some(item) = segments
        .iter_mut()
        .find(|item| item.migration_id == id && item.role == MigrationRole::Source)
      else {
        return Ok(());
      };
      item.state = SegmentState::Deleted;
    }
    Event::Activate(id) => {
      let Some(item) = segments
        .iter_mut()
        .find(|item| item.migration_id == id && item.role == MigrationRole::Target)
      else {
        return Ok(());
      };
      item.state = SegmentState::Completed;
    }
    Event::None => return Ok(()),
  }
  while segments.len() > HISTORY_LIMIT {
    let Some(index) = segments
      .iter()
      .position(|item| matches!(item.state, SegmentState::Completed | SegmentState::Deleted))
    else {
      break;
    };
    segments.remove(index);
  }
  let raw = sonic_rs::to_string(&segments).map_err(io::Error::other)?;
  record_kv_write(
    batch,
    cf,
    overlay,
    changes,
    MIGRATION_SEGMENTS_KEY.into(),
    Some(raw),
  );
  Ok(())
}

fn verify_range(
  db: &DB,
  cf: &impl rocksdb::AsColumnFamilyRef,
  overlay: &HashMap<String, Option<String>>,
  start: &Option<String>,
  end: &Option<String>,
) -> io::Result<RangeVerification> {
  let mut pending: BTreeMap<&str, &Option<String>> = overlay
    .iter()
    .filter(|(key, _)| !key.starts_with('\0') && types_kv::key_in_bounds(key, start, end))
    .map(|(key, value)| (key.as_str(), value))
    .collect();
  let mut digest = Sha256::new();
  let mut rows = 0u64;
  let mut bytes = 0u64;
  let mut add = |key: &[u8], value: &[u8]| {
    digest.update((key.len() as u64).to_be_bytes());
    digest.update(key);
    digest.update((value.len() as u64).to_be_bytes());
    digest.update(value);
    rows = rows.saturating_add(1);
    bytes = bytes.saturating_add((key.len() + value.len()) as u64);
  };
  let lower = start.as_deref().unwrap_or_default();
  for entry in db.iterator_cf(
    cf,
    rocksdb::IteratorMode::From(lower.as_bytes(), rocksdb::Direction::Forward),
  ) {
    let (key, value) = entry.map_err(io::Error::other)?;
    if end
      .as_ref()
      .is_some_and(|end| key.as_ref() >= end.as_bytes())
    {
      break;
    }
    if key.starts_with(b"\0") {
      continue;
    }
    while pending
      .first_key_value()
      .is_some_and(|(next, _)| next.as_bytes() < key.as_ref())
    {
      if let Some((next, Some(value))) = pending.pop_first() {
        add(next.as_bytes(), value.as_bytes());
      }
    }
    let key_text = std::str::from_utf8(&key).map_err(io::Error::other)?;
    match pending.remove(key_text) {
      Some(Some(value)) => add(&key, value.as_bytes()),
      Some(None) => {}
      None => add(&key, &value),
    }
  }
  for (key, value) in pending {
    if let Some(value) = value {
      add(key.as_bytes(), value.as_bytes());
    }
  }
  let sha256 = digest
    .finalize()
    .iter()
    .map(|byte| format!("{byte:02x}"))
    .collect();
  Ok(RangeVerification {
    rows,
    bytes,
    sha256,
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn migration_verification_merges_persisted_rows_with_pending_updates_and_detects_value_changes()
  -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let mut options = rocksdb::Options::default();
    options.create_if_missing(true);
    options.create_missing_column_families(true);
    let db = DB::open_cf(&options, directory.path(), ["sm_data"])?;
    let cf = db.cf_handle("sm_data").unwrap();
    for (key, value) in [
      ("", "empty"),
      ("b", "before"),
      ("c", "removed"),
      ("e", "untouched"),
      ("z", "outside"),
      ("\0internal", "excluded"),
    ] {
      db.put_cf(cf, key, value)?;
    }
    let overlay = HashMap::from([
      ("a".into(), Some("first".into())),
      ("b".into(), Some("after".into())),
      ("c".into(), None),
      ("x".into(), Some("last".into())),
      ("z".into(), None),
      ("\0internal".into(), Some("also excluded".into())),
    ]);
    let before = verify_range(&db, cf, &overlay, &None, &Some("z".into()))?;
    assert_eq!(before.rows, 5);
    for (key, value) in &overlay {
      match value {
        Some(value) => db.put_cf(cf, key, value)?,
        None => db.delete_cf(cf, key)?,
      }
    }
    assert_eq!(
      before,
      verify_range(&db, cf, &HashMap::new(), &None, &Some("z".into()))?
    );
    db.put_cf(cf, "b", "other")?;
    let changed = verify_range(&db, cf, &HashMap::new(), &None, &Some("z".into()))?;
    assert_eq!((before.rows, before.bytes), (changed.rows, changed.bytes));
    assert_ne!(before.sha256, changed.sha256);
    db.delete_cf(cf, "e")?;
    assert_eq!(
      verify_range(&db, cf, &HashMap::new(), &None, &Some("z".into()))?.rows,
      4
    );
    Ok(())
  }
}
