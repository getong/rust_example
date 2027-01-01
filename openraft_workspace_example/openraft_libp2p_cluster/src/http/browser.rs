//! Bounded, local-node inspection over HTTP, using the node's existing DB handle.
use std::sync::Arc;

use anyhow::Context;
use axum::{
  extract::{Query, State},
  http::StatusCode,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rocksdb::{DB, Direction, IteratorMode};
use serde::Deserialize;

use super::{AppState, Json};
use crate::browser_protocol::{CellValue, MigrationMark, MigrationSegment, Page, Row};

const PAGE_SIZE: usize = 100;
const PREVIEW_BYTES: usize = 4096;
const COLUMN_FAMILIES: [&str; 5] = ["default", "sm_data", "sm_meta", "meta", "logs"];

#[derive(Debug, Default, Deserialize)]
pub struct BrowseQuery {
  #[serde(alias = "group")]
  pub group_id: Option<String>,
  pub cf: Option<String>,
  #[serde(default)]
  pub prefix: String,
  pub cursor: Option<String>,
}

impl BrowseQuery {
  fn validate(&self) -> Result<Option<Vec<u8>>, (StatusCode, String)> {
    if !COLUMN_FAMILIES.contains(&self.cf.as_deref().unwrap_or("sm_data")) {
      return Err((StatusCode::BAD_REQUEST, "unknown column family".into()));
    }
    let after = self
      .cursor
      .as_ref()
      .map(|cursor| URL_SAFE_NO_PAD.decode(cursor))
      .transpose()
      .map_err(|_| (StatusCode::BAD_REQUEST, "invalid cursor".into()))?;
    if after
      .as_ref()
      .is_some_and(|key| !key.starts_with(self.prefix.as_bytes()))
    {
      return Err((
        StatusCode::BAD_REQUEST,
        "cursor does not match prefix".into(),
      ));
    }
    Ok(after)
  }
}

pub async fn entries(
  State(state): State<Arc<AppState>>,
  Query(query): Query<BrowseQuery>,
) -> Result<Json<Page>, (StatusCode, String)> {
  let after = query.validate()?;
  let group_id = query
    .group_id
    .clone()
    .filter(|id| !id.is_empty())
    .unwrap_or_else(|| state.default_group.clone());
  let group = state.registry.get(&group_id).ok_or_else(|| {
    (
      StatusCode::NOT_FOUND,
      format!("group not hosted on this node: {group_id}"),
    )
  })?;
  let db = group.kv_data.primary_db();
  let result = tokio::task::spawn_blocking(move || read_page(&db, group_id, query, after))
    .await
    .context("join RocksDB browse task")
    .and_then(|result| result);
  result.map(Json).map_err(|error| {
    tracing::warn!(%error, "rocksdb HTTP browse failed");
    (
      StatusCode::INTERNAL_SERVER_ERROR,
      "failed to read node database".into(),
    )
  })
}

/// Called only from a blocking worker. No filesystem paths come from clients.
pub(crate) fn read_page(
  db: &DB,
  group_id: String,
  query: BrowseQuery,
  after: Option<Vec<u8>>,
) -> anyhow::Result<Page> {
  let column_family = query.cf.unwrap_or_else(|| "sm_data".into());
  let cf = db
    .cf_handle(&column_family)
    .context("column family unavailable")?;
  let column_families = COLUMN_FAMILIES
    .iter()
    .filter(|name| db.cf_handle(name).is_some())
    .map(|name| (*name).to_owned())
    .collect();
  let snapshot = db.snapshot();
  let migration_segments: Vec<MigrationSegment> = match db.cf_handle("sm_data") {
    Some(data_cf) => snapshot
      .get_cf(data_cf, crate::types_kv::MIGRATION_SEGMENTS_KEY)?
      .map(|raw| sonic_rs::from_slice(&raw))
      .transpose()?
      .unwrap_or_default(),
    None => Vec::new(),
  };
  let start = after.as_deref().unwrap_or(query.prefix.as_bytes());
  let mut rows = Vec::with_capacity(PAGE_SIZE);
  let mut last_key = None;
  let mut next = None;
  for item in snapshot.iterator_cf(cf, IteratorMode::From(start, Direction::Forward)) {
    let (key, value) = item.context("iterate node database")?;
    if !key.starts_with(query.prefix.as_bytes()) {
      break;
    }
    if after
      .as_deref()
      .is_some_and(|cursor| key.as_ref() <= cursor)
    {
      continue;
    }
    if rows.len() == PAGE_SIZE {
      next = last_key.map(|key: Vec<u8>| URL_SAFE_NO_PAD.encode(key));
      break;
    }
    rows.push(Row {
      key: preview(&key),
      value: structured_value(&value),
      key_bytes: key.len(),
      value_bytes: value.len(),
      migrations: if column_family == "sm_data" && !key.starts_with(b"\0") {
        std::str::from_utf8(&key)
          .ok()
          .map(|key| {
            migration_segments
              .iter()
              .filter(|segment| crate::types_kv::key_in_bounds(key, &segment.start, &segment.end))
              .map(|segment| MigrationMark {
                migration_id: segment.migration_id.clone(),
                role: segment.role,
                state: segment.state,
              })
              .collect()
          })
          .unwrap_or_default()
      } else {
        Vec::new()
      },
    });
    last_key = Some(key.to_vec());
  }
  Ok(Page {
    group_id,
    column_families,
    column_family,
    rows,
    next,
    migration_segments,
  })
}

fn structured_value(bytes: &[u8]) -> CellValue {
  // Bound parsing and payload cost before allocating a JSON tree.
  if bytes.len() > PREVIEW_BYTES {
    return CellValue::Truncated;
  }
  let Ok(text) = std::str::from_utf8(bytes) else {
    return CellValue::Binary;
  };
  if text
    .chars()
    .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
  {
    return CellValue::Binary;
  }
  match sonic_rs::from_str(text) {
    Ok(value) => CellValue::Json(value),
    Err(_) if text.trim_start().starts_with(['{', '[']) => CellValue::InvalidJson,
    Err(_) => CellValue::Text(text.to_owned()),
  }
}

fn preview(bytes: &[u8]) -> String {
  let mut end = bytes.len().min(PREVIEW_BYTES);
  // Avoid mislabeling UTF-8 as binary if the preview ends inside a code point.
  if let Err(error) = std::str::from_utf8(&bytes[.. end]) {
    if error.error_len().is_none() && bytes.len() > end {
      end = error.valid_up_to();
    }
  }
  let mut result = match std::str::from_utf8(&bytes[.. end]) {
    Ok(text)
      if !text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t') =>
    {
      text.to_owned()
    }
    _ => {
      use std::fmt::Write;
      let mut text = String::from("hex: ");
      for byte in &bytes[.. end] {
        let _ = write!(text, "{byte:02x}");
      }
      text
    }
  };
  if bytes.len() > end {
    result.push_str(&format!(" … [仅预览前 {end} / {} 字节]", bytes.len()));
  }
  result
}

#[cfg(test)]
mod tests {
  use sonic_rs::JsonValueTrait;

  use super::*;

  #[test]
  fn structured_values_preserve_types_and_bound_payloads() {
    let value = structured_value(br#"{"id":18446744073709551615,"active":true,"note":null}"#);
    assert!(matches!(&value, CellValue::Json(data)
      if data["id"].as_u64() == Some(u64::MAX) && data["active"] == true && data["note"].is_null()));
    // JSON objects are nested objects on the wire, not escaped JSON strings.
    let wire = sonic_rs::to_string(&value).unwrap();
    let wire: sonic_rs::Value = sonic_rs::from_str(&wire).unwrap();
    assert!(wire["data"].is_object());
    assert!(matches!(structured_value(b"null"), CellValue::Json(data) if data.is_null()));
    assert!(matches!(
      structured_value(b"hex: ordinary text"),
      CellValue::Text(_)
    ));
    assert!(matches!(
      structured_value(b"{broken"),
      CellValue::InvalidJson
    ));
    assert!(matches!(structured_value(&[0, 255]), CellValue::Binary));
    assert!(matches!(
      structured_value(&vec![b'a'; PREVIEW_BYTES + 1]),
      CellValue::Truncated
    ));
  }

  #[test]
  fn pagination_reads_primary_and_preserves_binary_cursor() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut options = rocksdb::Options::default();
    options.create_if_missing(true);
    options.create_missing_column_families(true);
    let db = DB::open_cf(&options, dir.path(), ["sm_data", "logs"])?;
    let cf = db.cf_handle("sm_data").unwrap();
    for i in 0 .. 105u8 {
      db.put_cf(cf, [b't', i, 255], b"value")?;
    }
    db.put_cf(cf, b"other", b"excluded")?;
    let query = BrowseQuery {
      prefix: "t".into(),
      ..Default::default()
    };
    let first = read_page(&db, "users".into(), query, None)?;
    assert_eq!(first.rows.len(), 100);
    assert_eq!(first.rows[0].key, "hex: 7400ff");
    let query = BrowseQuery {
      prefix: "t".into(),
      cursor: first.next,
      ..Default::default()
    };
    let after = query.validate().unwrap();
    assert_eq!(after.as_deref(), Some([b't', 99, 255].as_slice()));
    db.put_cf(cf, [b't', 105, 255], b"new")?;
    let second = read_page(&db, "users".into(), query, after)?;
    assert_eq!(second.rows.len(), 6);
    assert!(second.next.is_none());
    let empty = read_page(
      &db,
      "users".into(),
      BrowseQuery {
        cf: Some("logs".into()),
        ..Default::default()
      },
      None,
    )?;
    assert!(empty.rows.is_empty());
    Ok(())
  }

  #[test]
  fn validates_query_and_bounds_previews() {
    for query in [
      BrowseQuery {
        cf: Some("missing".into()),
        ..Default::default()
      },
      BrowseQuery {
        cursor: Some("!".into()),
        ..Default::default()
      },
      BrowseQuery {
        prefix: "a".into(),
        cursor: Some(URL_SAFE_NO_PAD.encode(b"b")),
        ..Default::default()
      },
    ] {
      assert_eq!(query.validate().unwrap_err().0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(preview("你好".as_bytes()), "你好");
    assert_eq!(preview(&[0, 255]), "hex: 00ff");
    assert!(preview(&vec![b'a'; 5000]).contains("4096 / 5000"));
    assert!(!preview("你".repeat(2000).as_bytes()).starts_with("hex:"));
  }

  #[test]
  fn migration_annotations_use_raw_keys_and_survive_empty_deleted_ranges() -> anyhow::Result<()> {
    use crate::browser_protocol::{MigrationRole, SegmentState};

    let directory = tempfile::tempdir()?;
    let mut options = rocksdb::Options::default();
    options.create_if_missing(true);
    options.create_missing_column_families(true);
    let db = DB::open_cf(&options, directory.path(), ["sm_data", "logs"])?;
    let cf = db.cf_handle("sm_data").unwrap();
    let long_key = "a".repeat(PREVIEW_BYTES + 10);
    let segment = MigrationSegment {
      migration_id: "mig-visible".into(),
      role: MigrationRole::Target,
      start: Some(long_key.clone()),
      end: Some("m".into()),
      state: SegmentState::Completed,
      attempt: Some(5),
      batches: 2,
      upserts: 7,
      deletes: 1,
      verification: None,
    };
    db.put_cf(
      cf,
      crate::types_kv::MIGRATION_SEGMENTS_KEY,
      sonic_rs::to_vec(&vec![segment.clone()])?,
    )?;
    db.put_cf(cf, &long_key, "value")?;
    db.put_cf(cf, "m", "outside")?;
    let page = read_page(
      &db,
      "users".into(),
      BrowseQuery {
        prefix: "a".into(),
        ..Default::default()
      },
      None,
    )?;
    assert_eq!(page.migration_segments, vec![segment.clone()]);
    assert_eq!(page.rows[0].migrations[0].migration_id, "mig-visible");
    assert_eq!(page.rows[0].migrations[0].state, SegmentState::Completed);
    let page = read_page(
      &db,
      "users".into(),
      BrowseQuery {
        prefix: "m".into(),
        ..Default::default()
      },
      None,
    )?;
    assert!(page.rows[0].migrations.is_empty());
    let page = read_page(
      &db,
      "users".into(),
      BrowseQuery {
        prefix: "\0".into(),
        ..Default::default()
      },
      None,
    )?;
    assert!(page.rows.iter().all(|row| row.migrations.is_empty()));
    db.delete_cf(cf, &long_key)?;
    let mut deleted = segment;
    deleted.state = SegmentState::Deleted;
    deleted.role = MigrationRole::Source;
    db.put_cf(
      cf,
      crate::types_kv::MIGRATION_SEGMENTS_KEY,
      sonic_rs::to_vec(&vec![deleted])?,
    )?;
    let page = read_page(
      &db,
      "users".into(),
      BrowseQuery {
        prefix: "a".into(),
        ..Default::default()
      },
      None,
    )?;
    assert!(page.rows.is_empty());
    assert_eq!(page.migration_segments[0].state, SegmentState::Deleted);
    let legacy: Page = sonic_rs::from_str(
      r#"{"group_id":"users","column_families":[],"column_family":"sm_data","rows":[{"key":"key","value":{"kind":"text","data":"value"},"key_bytes":3,"value_bytes":5}],"next":null}"#,
    )?;
    assert!(legacy.migration_segments.is_empty());
    assert!(legacy.rows[0].migrations.is_empty());
    Ok(())
  }
}
