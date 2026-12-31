use std::{collections::BTreeMap, sync::Arc};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openraft::BasicNode;
use openraft_libp2p_cluster::{
  NodeId,
  sharding::{
    ShardLayout, ShardTopology, TopologyGroup,
    pagination::{
      MAX_DATA_BYTES, MAX_RESPONSE_BYTES, PageRequest, ScanRequest, ScanResponse, ScanSession,
      prefix_end, read_page,
    },
  },
  store::KvData,
  types_kv::{RANGE_FENCE_STATE_KEY, RangeFence},
};
use rocksdb::{DB, Options};

struct Store {
  data: KvData,
  primary: Arc<DB>,
  _directory: tempfile::TempDir,
}

#[test]
fn scan_consistency_is_explicit_and_unsupported_snapshots_are_rejected() {
  use openraft_libp2p_cluster::sharding::pagination::ScanConsistency;
  let legacy: ScanRequest = sonic_rs::from_str(r#"{"collection":"users"}"#).unwrap();
  assert_eq!(legacy.consistency, ScanConsistency::KeysetBestEffort);
  let explicit: ScanRequest =
    sonic_rs::from_str(r#"{"collection":"users","consistency":"keyset_best_effort"}"#).unwrap();
  assert!(ScanSession::new(&explicit).is_ok());
  assert!(
    sonic_rs::from_str::<ScanRequest>(r#"{"collection":"users","consistency":"snapshot"}"#)
      .is_err()
  );
}

impl Store {
  fn new(entries: &[(&str, &str)]) -> Self {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("primary");
    let mut options = Options::default();
    options.create_if_missing(true);
    options.create_missing_column_families(true);
    let primary =
      Arc::new(DB::open_cf(&options, &path, ["meta", "sm_meta", "sm_data", "logs"]).unwrap());
    let data = KvData::open(primary.clone(), &path).unwrap();
    let store = Self {
      data,
      primary,
      _directory: directory,
    };
    for (key, value) in entries {
      store.put(key, value);
    }
    store
  }

  fn put(&self, key: &str, value: &str) {
    let cf = self.primary.cf_handle("sm_data").unwrap();
    self.primary.put_cf(&cf, key, value).unwrap();
  }
}

fn topology(boundaries: &[&str], version: u64) -> ShardTopology {
  let replicas = BTreeMap::from([(
    NodeId::new("local"),
    BasicNode {
      addr: "local".into(),
    },
  )]);
  let layout = ShardLayout {
    groups: BTreeMap::from([
      ("tasks".into(), replicas.clone()),
      ("users".into(), replicas.clone()),
    ]),
  };
  let mut topology = ShardTopology::from_layout(&layout);
  topology.version = version;
  topology.groups.remove("users");
  for index in 0 ..= boundaries.len() {
    topology.groups.insert(
      format!("users-{index}"),
      TopologyGroup {
        collection: "users".into(),
        replicas: replicas.clone(),
        start: index
          .checked_sub(1)
          .map(|position| boundaries[position].to_owned()),
        end: boundaries.get(index).map(|boundary| (*boundary).to_owned()),
      },
    );
  }
  topology
}

fn request(limit: usize, cursor: Option<String>) -> ScanRequest {
  ScanRequest {
    consistency: Default::default(),
    collection: "users".into(),
    prefix: None,
    limit: Some(limit),
    cursor,
  }
}

async fn page(
  store: &Store,
  topology: &ShardTopology,
  query: &ScanRequest,
  reads: usize,
) -> ScanResponse {
  let mut session = ScanSession::new(query).unwrap();
  let ranges = session.ranges(topology).unwrap();
  let mut count = 0;
  let mut stopped = false;
  for (id, group) in ranges {
    if session.is_full() {
      stopped = true;
      break;
    }
    let Some(request) = session.request(&id, &group, topology.version) else {
      continue;
    };
    if count == reads {
      stopped = true;
      break;
    }
    count += 1;
    match read_page(&store.data, &request).await {
      Ok(response) => session.accept(&request, response).unwrap(),
      Err(error) if error == "scan entry exceeds page byte limit" && session.has_entries() => {
        stopped = true;
        break;
      }
      Err(error) => panic!("page read failed: {error}"),
    }
  }
  if !stopped && !session.is_full() {
    session.complete();
  }
  session.finish(topology.version).unwrap()
}

fn keys(response: &ScanResponse) -> Vec<&str> {
  response
    .entries
    .iter()
    .map(|entry| entry.key.as_str())
    .collect()
}

#[tokio::test]
async fn primary_snapshot_pages_are_ordered_and_preserve_empty_and_boundary_keys() {
  let store = Store::new(&[
    ("", "empty"),
    ("a", "one"),
    ("m", "boundary"),
    ("z", "last"),
    ("\0secret", "hidden"),
  ]);
  let topology = topology(&["m", "z"], 1);
  let first = page(&store, &topology, &request(2, None), 128).await;
  assert_eq!(keys(&first), ["", "a"]);
  let second = page(&store, &topology, &request(2, first.cursor), 128).await;
  assert_eq!(keys(&second), ["m", "z"]);
  assert!(second.cursor.is_none());
}

#[tokio::test]
async fn logical_cursor_survives_split_merge_and_physical_group_replacement() {
  let store = Store::new(&[
    ("a", "1"),
    ("b", "2"),
    ("c", "3"),
    ("m", "4"),
    ("n", "5"),
    ("z", "6"),
  ]);
  let first = page(&store, &topology(&[], 1), &request(2, None), 128).await;
  assert_eq!(keys(&first), ["a", "b"]);
  let split = topology(&["b", "m"], 2);
  let second = page(&store, &split, &request(2, first.cursor), 128).await;
  assert_eq!(keys(&second), ["c", "m"]);
  let mut merged = topology(&[], 3);
  let owner = merged.groups.remove("users-0").unwrap();
  merged.groups.insert("users-replacement".into(), owner);
  let third = page(&store, &merged, &request(2, second.cursor), 128).await;
  assert_eq!(keys(&third), ["n", "z"]);
  assert!(third.cursor.is_none());
}

#[tokio::test]
async fn empty_range_progress_survives_merge_without_skipping_inclusive_boundary() {
  let store = Store::new(&[("m", "boundary"), ("z", "last")]);
  let first = page(
    &store,
    &topology(&["b", "m", "t"], 1),
    &request(100, None),
    2,
  )
  .await;
  assert!(first.entries.is_empty());
  assert!(first.cursor.is_some());
  let second = page(&store, &topology(&[], 2), &request(100, first.cursor), 128).await;
  assert_eq!(keys(&second), ["m", "z"]);
  assert!(second.cursor.is_none());
}

#[tokio::test]
async fn many_empty_ranges_make_bounded_progress_instead_of_rescanning_forever() {
  let boundaries = (0 .. 150)
    .map(|index| format!("k{index:03}"))
    .collect::<Vec<_>>();
  let bounds = boundaries.iter().map(String::as_str).collect::<Vec<_>>();
  let store = Store::new(&[("k149", "boundary"), ("z", "last")]);
  let topology = topology(&bounds, 1);
  let mut cursor = None;
  let mut found = Vec::new();
  for attempt in 0 .. 152 {
    let result = page(&store, &topology, &request(100, cursor.clone()), 1).await;
    found.extend(result.entries.into_iter().map(|entry| entry.key));
    if result.cursor.is_none() {
      assert_eq!(found, ["k149", "z"]);
      return;
    }
    assert_ne!(result.cursor, cursor, "cursor stalled at page {attempt}");
    cursor = result.cursor;
  }
  panic!("empty range scan did not terminate");
}

#[tokio::test]
async fn prefix_pages_use_unicode_bounds_and_skip_unrelated_keys() {
  let store = Store::new(&[
    ("a", "outside"),
    ("用户:1", "one"),
    ("用户:2", "two"),
    ("用户;1", "outside"),
  ]);
  let topology = topology(&["用户:2"], 4);
  let mut query = request(1, None);
  query.prefix = Some("用户:".into());
  let first = page(&store, &topology, &query, 128).await;
  assert_eq!(keys(&first), ["用户:1"]);
  query.cursor = first.cursor;
  let second = page(&store, &topology, &query, 128).await;
  assert_eq!(keys(&second), ["用户:2"]);
  assert!(second.cursor.is_none());
  assert_eq!(prefix_end("a\u{d7ff}"), Some("a\u{e000}".into()));
  assert_eq!(prefix_end("a\u{10ffff}"), Some("b".into()));
  assert_eq!(prefix_end("\u{10ffff}"), None);
}

#[tokio::test]
async fn cursor_is_bound_to_collection_and_prefix_and_rejects_invalid_positions() {
  let store = Store::new(&[("a", "one"), ("b", "two")]);
  let first = page(&store, &topology(&[], 1), &request(1, None), 128).await;
  let mut query = request(1, first.cursor.clone());
  query.collection = "other".into();
  assert!(ScanSession::new(&query).is_err());
  query.collection = "users".into();
  query.prefix = Some("b".into());
  assert!(ScanSession::new(&query).is_err());
  query.prefix = None;
  query.cursor = Some("!".into());
  assert!(ScanSession::new(&query).is_err());
  query.cursor = Some(
    URL_SAFE_NO_PAD
      .encode(br#"{"version":1,"collection":"users","prefix":"","last_key":"m","next_start":"a"}"#),
  );
  assert!(ScanSession::new(&query).is_err());
  for limit in [0, 1001] {
    assert!(ScanSession::new(&request(limit, None)).is_err());
  }
}

#[tokio::test]
async fn fences_fail_closed_and_half_open_nonoverlapping_fences_are_allowed() {
  let store = Store::new(&[("a", "one"), ("m", "outside")]);
  let topology = topology(&["m"], 1);
  let session = ScanSession::new(&request(100, None)).unwrap();
  let (id, group) = &session.ranges(&topology).unwrap()[0];
  let request = session.request(id, group, 1).unwrap();
  store.put(
    RANGE_FENCE_STATE_KEY,
    &sonic_rs::to_string(&vec![RangeFence {
      id: "outside".into(),
      start: Some("m".into()),
      end: None,
    }])
    .unwrap(),
  );
  assert_eq!(
    read_page(&store.data, &request)
      .await
      .unwrap()
      .entries
      .len(),
    1
  );
  store.put(
    RANGE_FENCE_STATE_KEY,
    &sonic_rs::to_string(&vec![RangeFence {
      id: "overlap".into(),
      start: Some("a".into()),
      end: Some("b".into()),
    }])
    .unwrap(),
  );
  assert!(
    read_page(&store.data, &request)
      .await
      .unwrap_err()
      .contains("fence")
  );
  store.put(RANGE_FENCE_STATE_KEY, "invalid JSON");
  assert!(
    read_page(&store.data, &request)
      .await
      .unwrap_err()
      .contains("fence")
  );
}

#[tokio::test]
async fn byte_limits_preserve_resume_position_and_reject_oversized_single_rows() {
  let value = "v".repeat(48 * 1024);
  let store = Store::new(&[("a", &value), ("b", &value), ("c", &value)]);
  let topology = topology(&[], 1);
  let first = page(&store, &topology, &request(1000, None), 128).await;
  assert_eq!(keys(&first), ["a"]);
  assert!(sonic_rs::to_vec(&first).unwrap().len() <= MAX_RESPONSE_BYTES);
  let second = page(&store, &topology, &request(1000, first.cursor), 128).await;
  assert_eq!(keys(&second), ["b"]);
  let session = ScanSession::new(&request(1000, None)).unwrap();
  let group = &topology.groups["users-0"];
  let mut request = session.request("users-0", group, 1).unwrap();
  request.max_bytes = 1024;
  assert!(
    read_page(&store.data, &request)
      .await
      .unwrap_err()
      .contains("exceeds")
  );
  let escaped = "\u{1}".repeat(MAX_DATA_BYTES / 5);
  let escaped_store = Store::new(&[("a", &escaped)]);
  request.max_bytes = MAX_DATA_BYTES;
  assert!(
    read_page(&escaped_store.data, &request)
      .await
      .unwrap_err()
      .contains("exceeds")
  );
}

#[tokio::test]
async fn concurrent_inserts_obey_keyset_semantics_without_losing_unchanged_rows() {
  let store = Store::new(&[("a", "1"), ("c", "3"), ("e", "5")]);
  let topology = topology(&["c"], 1);
  let first = page(&store, &topology, &request(1, None), 128).await;
  assert_eq!(keys(&first), ["a"]);
  assert_eq!(first.consistency, Default::default());
  store.put("0", "inserted behind cursor");
  store.put("b", "inserted ahead of cursor");
  let second = page(&store, &topology, &request(100, first.cursor), 128).await;
  assert_eq!(keys(&second), ["b", "c", "e"]);
}

#[tokio::test]
async fn exhausted_byte_budget_returns_partial_page_before_the_next_large_boundary_row() {
  let value = "v".repeat(48 * 1024);
  let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"];
  let entries = names
    .iter()
    .map(|key| (*key, value.as_str()))
    .collect::<Vec<_>>();
  let store = Store::new(&entries);
  let topology = topology(&names[1 ..], 1);
  let first = page(&store, &topology, &request(1000, None), 128).await;
  assert_eq!(keys(&first), names[.. 10]);
  let second = page(&store, &topology, &request(1000, first.cursor), 128).await;
  assert_eq!(keys(&second), names[10 ..]);
  assert!(second.cursor.is_none());
}

#[test]
fn absent_limit_defaults_to_one_hundred() {
  let query: ScanRequest = sonic_rs::from_str(r#"{"collection":"users"}"#).unwrap();
  let session = ScanSession::new(&query).unwrap();
  let topology = topology(&[], 1);
  let request = session
    .request("users-0", &topology.groups["users-0"], 1)
    .unwrap();
  assert_eq!(request.max_entries, 100);
}

#[test]
fn stale_responses_and_topology_gaps_are_rejected() {
  let mut topology = topology(&["m"], 1);
  let query = request(100, None);
  let mut session = ScanSession::new(&query).unwrap();
  topology.groups.get_mut("users-1").unwrap().start = Some("n".into());
  assert!(session.ranges(&topology).is_err());
  let page = PageRequest {
    topology_version: 1,
    group_id: "users-0".into(),
    collection: "users".into(),
    start: None,
    end: Some("m".into()),
    prefix: String::new(),
    after: None,
    next_start: None,
    max_entries: 100,
    max_bytes: MAX_DATA_BYTES,
  };
  assert!(
    session
      .accept(
        &page,
        openraft_libp2p_cluster::sharding::pagination::PageResponse {
          topology_version: 2,
          entries: Vec::new(),
          done: true,
        }
      )
      .is_err()
  );
  assert!(
    session
      .accept(
        &page,
        openraft_libp2p_cluster::sharding::pagination::PageResponse {
          topology_version: 1,
          entries: Vec::new(),
          done: false,
        }
      )
      .is_err()
  );
}
