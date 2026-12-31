use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use super::{ShardTopology, TopologyGroup, admin::call_group_admin};
use crate::{
  GroupHandle, GroupId, GroupRegistry, groups,
  network::transport::Libp2pNetworkFactory,
  proto::raft_kv::{
    ErrorResponse, RaftKvResponse, ShardAdminRequest, ShardAdminResponse, raft_kv_response::Op,
  },
  store::{KvData, ensure_linearizable_read},
  types_kv::{KvPair, RANGE_FENCE_STATE_KEY, RangeFence, bounds_overlap, key_in_bounds},
};

pub const MAX_LIMIT: usize = 1_000;
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
pub const MAX_DATA_BYTES: usize = MAX_RESPONSE_BYTES / 2;
pub const MAX_CURSOR_BYTES: usize = MAX_RESPONSE_BYTES / 4;
pub const MAX_RPC_CALLS: usize = 128;
pub const PAGE_RPC_COST: usize = 3;
pub const MAX_ATTEMPTS: usize = 3;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScanConsistency {
  #[default]
  KeysetBestEffort,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScanRequest {
  #[serde(default)]
  pub consistency: ScanConsistency,
  pub collection: String,
  #[serde(default)]
  pub prefix: Option<String>,
  #[serde(default)]
  pub limit: Option<usize>,
  #[serde(default)]
  pub cursor: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
  version: u8,
  collection: String,
  prefix: String,
  last_key: Option<String>,
  next_start: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ScanResponse {
  #[serde(default)]
  pub consistency: ScanConsistency,
  pub collection: String,
  pub entries: Vec<KvPair>,
  pub cursor: Option<String>,
  pub topology_version: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PageRequest {
  pub topology_version: u64,
  pub group_id: GroupId,
  pub collection: String,
  pub start: Option<String>,
  pub end: Option<String>,
  pub prefix: String,
  pub after: Option<String>,
  pub next_start: Option<String>,
  pub max_entries: usize,
  pub max_bytes: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PageResponse {
  pub topology_version: u64,
  pub entries: Vec<KvPair>,
  pub done: bool,
}

pub fn prefix_end(prefix: &str) -> Option<String> {
  for (index, character) in prefix.char_indices().rev() {
    let mut next = u32::from(character) + 1;
    if (0xd800 ..= 0xdfff).contains(&next) {
      next = 0xe000;
    }
    if let Some(character) = char::from_u32(next) {
      let mut end = prefix[.. index].to_owned();
      end.push(character);
      return Some(end);
    }
  }
  None
}

fn lower_bound(bounds: &[Option<String>]) -> Option<String> {
  bounds.iter().flatten().max().cloned()
}

fn upper_bound(left: &Option<String>, right: &Option<String>) -> Option<String> {
  match (left, right) {
    (Some(left), Some(right)) => Some(left.min(right).clone()),
    (Some(bound), None) | (None, Some(bound)) => Some(bound.clone()),
    (None, None) => None,
  }
}

impl PageRequest {
  fn bounds(&self) -> (Option<String>, Option<String>) {
    (
      lower_bound(&[
        self.start.clone(),
        Some(self.prefix.clone()),
        self.next_start.clone(),
      ]),
      upper_bound(&self.end, &prefix_end(&self.prefix)),
    )
  }

  fn validate(&self) -> Result<(), String> {
    if self.max_entries == 0
      || self.max_entries > MAX_LIMIT
      || self.max_bytes == 0
      || self.max_bytes > MAX_DATA_BYTES
      || self.prefix.len() > 4096
    {
      return Err("invalid scan page limits".into());
    }
    if self
      .start
      .as_ref()
      .zip(self.end.as_ref())
      .is_some_and(|(start, end)| start >= end)
    {
      return Err("invalid scan page range".into());
    }
    Ok(())
  }
}

pub struct ScanSession {
  collection: String,
  prefix: String,
  limit: usize,
  last_key: Option<String>,
  next_start: Option<String>,
  entries: Vec<KvPair>,
  bytes: usize,
  complete: bool,
  stopped: bool,
  progressed: bool,
}

impl ScanSession {
  pub fn new(request: &ScanRequest) -> Result<Self, String> {
    let prefix = request.prefix.clone().unwrap_or_default();
    let limit = request.limit.unwrap_or(100);
    if !super::valid_group_id(&request.collection)
      || request.collection.len() > 256
      || prefix.len() > 4096
      || !(1 ..= MAX_LIMIT).contains(&limit)
    {
      return Err("invalid scan collection, prefix or limit".into());
    }
    let cursor = request
      .cursor
      .as_ref()
      .map(|encoded| {
        if encoded.len() > MAX_CURSOR_BYTES {
          return Err("scan cursor exceeds size limit".to_owned());
        }
        let bytes = URL_SAFE_NO_PAD
          .decode(encoded)
          .map_err(|_| "invalid scan cursor".to_owned())?;
        let cursor: Cursor =
          sonic_rs::from_slice(&bytes).map_err(|_| "invalid scan cursor".to_owned())?;
        if cursor.version != 1
          || cursor.collection != request.collection
          || cursor.prefix != prefix
          || cursor
            .last_key
            .as_ref()
            .is_some_and(|key| !key.starts_with(&prefix))
          || cursor
            .next_start
            .as_ref()
            .zip(cursor.last_key.as_ref())
            .is_some_and(|(start, key)| start <= key)
          || (cursor.last_key.is_none() && cursor.next_start.is_none())
        {
          return Err("scan cursor does not match collection, prefix or position".into());
        }
        Ok(cursor)
      })
      .transpose()?;
    Ok(Self {
      collection: request.collection.clone(),
      prefix,
      limit,
      last_key: cursor.as_ref().and_then(|cursor| cursor.last_key.clone()),
      next_start: cursor.and_then(|cursor| cursor.next_start),
      entries: Vec::new(),
      bytes: 0,
      complete: false,
      stopped: false,
      progressed: false,
    })
  }

  pub fn ranges(&self, topology: &ShardTopology) -> Result<Vec<(GroupId, TopologyGroup)>, String> {
    let mut ranges = topology
      .groups
      .iter()
      .filter(|(_, group)| group.collection == self.collection)
      .map(|(id, group)| (id.clone(), group.clone()))
      .collect::<Vec<_>>();
    ranges.sort_by(|left, right| left.1.start.cmp(&right.1.start));
    if ranges.is_empty() {
      return Err("scan collection not found".into());
    }
    if ranges
      .first()
      .is_none_or(|(_, group)| group.start.is_some())
      || ranges.last().is_none_or(|(_, group)| group.end.is_some())
      || ranges.windows(2).any(|pair| {
        pair[0].1.end.is_none() || pair[1].1.start.is_none() || pair[0].1.end != pair[1].1.start
      })
      || ranges.iter().any(|(_, group)| {
        group
          .start
          .as_ref()
          .zip(group.end.as_ref())
          .is_some_and(|(start, end)| start >= end)
      })
    {
      return Err("scan retry: collection ranges are not contiguous".into());
    }
    Ok(ranges)
  }

  pub fn request(&self, id: &str, group: &TopologyGroup, version: u64) -> Option<PageRequest> {
    if self.is_full() || self.complete {
      return None;
    }
    let request = PageRequest {
      topology_version: version,
      group_id: id.to_owned(),
      collection: self.collection.clone(),
      start: group.start.clone(),
      end: group.end.clone(),
      prefix: self.prefix.clone(),
      after: self.last_key.clone(),
      next_start: self.next_start.clone(),
      max_entries: self.limit - self.entries.len(),
      max_bytes: MAX_DATA_BYTES - self.bytes,
    };
    let (start, end) = request.bounds();
    if end.as_ref().is_some_and(|end| {
      start.as_ref().is_some_and(|start| start >= end)
        || self.last_key.as_ref().is_some_and(|key| key >= end)
    }) {
      return None;
    }
    Some(request)
  }

  pub fn accept(&mut self, request: &PageRequest, response: PageResponse) -> Result<(), String> {
    if response.topology_version != request.topology_version
      || response.entries.len() > request.max_entries
      || (!response.done && response.entries.is_empty())
    {
      return Err("scan retry: invalid or stale shard page".into());
    }
    let (start, end) = request.bounds();
    let mut previous = self.last_key.as_deref();
    let mut bytes = 0usize;
    for entry in &response.entries {
      if !key_in_bounds(&entry.key, &start, &end)
        || !entry.key.starts_with(&self.prefix)
        || entry.key.starts_with('\0')
        || previous.is_some_and(|key| entry.key.as_str() <= key)
      {
        return Err("scan retry: unordered or out-of-range shard page".into());
      }
      bytes += sonic_rs::to_vec(entry)
        .map_err(|error| error.to_string())?
        .len()
        + 1;
      previous = Some(&entry.key);
    }
    if bytes > request.max_bytes {
      return Err("scan entry exceeds page byte limit".into());
    }
    if let Some(entry) = response.entries.last() {
      self.last_key = Some(entry.key.clone());
    }
    self.entries.extend(response.entries);
    self.bytes += bytes;
    self.progressed = true;
    if response.done {
      self.next_start = end;
      self.complete = self.next_start.is_none()
        || prefix_end(&self.prefix)
          .is_some_and(|end| self.next_start.as_ref().is_some_and(|start| start >= &end));
    } else {
      self.next_start = None;
      self.stopped = true;
    }
    Ok(())
  }

  pub fn is_full(&self) -> bool {
    self.stopped || self.entries.len() >= self.limit || MAX_DATA_BYTES - self.bytes < 4096
  }

  pub fn has_entries(&self) -> bool {
    !self.entries.is_empty()
  }

  pub fn complete(&mut self) {
    self.complete = true;
  }

  pub fn finish(self, topology_version: u64) -> Result<ScanResponse, String> {
    if !self.complete && !self.progressed {
      return Err("scan retry: request budget exhausted before progress".into());
    }
    let cursor = if self.complete {
      None
    } else {
      let bytes = sonic_rs::to_vec(&Cursor {
        version: 1,
        collection: self.collection.clone(),
        prefix: self.prefix,
        last_key: self.last_key,
        next_start: if self.entries.is_empty() {
          self.next_start
        } else {
          None
        },
      })
      .map_err(|error| error.to_string())?;
      let encoded = URL_SAFE_NO_PAD.encode(bytes);
      if encoded.len() > MAX_CURSOR_BYTES {
        return Err("scan entry exceeds cursor byte limit".into());
      }
      Some(encoded)
    };
    let response = ScanResponse {
      consistency: ScanConsistency::KeysetBestEffort,
      collection: self.collection,
      entries: self.entries,
      cursor,
      topology_version,
    };
    if sonic_rs::to_vec(&response)
      .map_err(|error| error.to_string())?
      .len()
      > MAX_RESPONSE_BYTES
    {
      return Err("scan response exceeds page byte limit".into());
    }
    Ok(response)
  }
}

async fn check_fences(data: &KvData, request: &PageRequest) -> Result<(), String> {
  let raw = data
    .read_applied_value(RANGE_FENCE_STATE_KEY)
    .await
    .map_err(|error| error.to_string())?;
  let fences: Vec<RangeFence> = raw
    .map(|raw| sonic_rs::from_str(&raw))
    .transpose()
    .map_err(|_| "scan retry: invalid local range fences".to_owned())?
    .unwrap_or_default();
  if fences
    .iter()
    .any(|fence| bounds_overlap(&fence.start, &fence.end, &request.start, &request.end))
  {
    return Err("scan retry: local range fence overlaps owned range".into());
  }
  Ok(())
}

pub async fn read_page(data: &KvData, request: &PageRequest) -> Result<PageResponse, String> {
  request.validate()?;
  check_fences(data, request).await?;
  let (start, end) = request.bounds();
  if end
    .as_ref()
    .is_some_and(|end| start.as_ref().is_some_and(|start| start >= end))
  {
    return Ok(PageResponse {
      topology_version: request.topology_version,
      entries: Vec::new(),
      done: true,
    });
  }
  let after = request
    .after
    .clone()
    .filter(|after| start.as_ref().is_none_or(|start| after >= start));
  let (rows, mut done) = data
    .entries_in_range(
      start,
      end,
      after,
      request.max_entries,
      (request.max_bytes / 6).max(1),
    )
    .await
    .map_err(|error| error.to_string())?;
  let mut entries = Vec::new();
  let mut bytes = 0usize;
  for (key, value) in rows {
    let entry = KvPair { key, value };
    let size = sonic_rs::to_vec(&entry)
      .map_err(|error| error.to_string())?
      .len()
      + 1;
    if bytes + size > request.max_bytes {
      if entries.is_empty() {
        return Err("scan entry exceeds page byte limit".into());
      }
      done = false;
      break;
    }
    bytes += size;
    entries.push(entry);
  }
  check_fences(data, request).await?;
  Ok(PageResponse {
    topology_version: request.topology_version,
    entries,
    done,
  })
}

async fn fresh_topology(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
) -> Result<ShardTopology, String> {
  match network {
    Some(network) => {
      call_group_admin(
        registry,
        network,
        groups::TASKS,
        "get_topology",
        &sonic_rs::json!({}),
      )
      .await
    }
    None => registry
      .shard_topology()
      .map(|topology| (*topology).clone())
      .ok_or_else(|| "scan retry: topology unavailable".to_owned()),
  }
}

fn validate_topology(
  topology: &ShardTopology,
  physical_group: &str,
  request: &PageRequest,
) -> Result<(), String> {
  if request.group_id != physical_group
    || topology.version != request.topology_version
    || topology.groups.get(physical_group).is_none_or(|group| {
      group.collection != request.collection
        || group.start != request.start
        || group.end != request.end
    })
  {
    return Err("scan retry: shard bounds or topology changed".into());
  }
  Ok(())
}

pub(crate) async fn handle_page(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  physical_group: &str,
  group: GroupHandle,
  admin: ShardAdminRequest,
) -> RaftKvResponse {
  handle_page_inner(registry, network, physical_group, group, admin).await
}

fn handle_page_inner<'request>(
  registry: &'request GroupRegistry,
  network: Option<&'request Libp2pNetworkFactory>,
  physical_group: &'request str,
  group: GroupHandle,
  admin: ShardAdminRequest,
) -> BoxFuture<'request, RaftKvResponse> {
  Box::pin(async move {
    let result = async {
      let request: PageRequest =
        sonic_rs::from_str(&admin.payload).map_err(|_| "invalid scan page payload".to_owned())?;
      request.validate()?;
      let _migration_guard = group.migration_fence.lock().await;
      ensure_linearizable_read(&group.raft)
        .await
        .map_err(|error| format!("linearizable read failed: {error:?}"))?;
      let topology = fresh_topology(registry, network).await?;
      validate_topology(&topology, physical_group, &request)?;
      let response = read_page(&group.kv_data, &request).await?;
      let confirmed = fresh_topology(registry, network).await?;
      validate_topology(&confirmed, physical_group, &request)?;
      sonic_rs::to_string(&response).map_err(|error| error.to_string())
    }
    .await;
    match result {
      Ok(payload) => RaftKvResponse {
        op: Some(Op::ShardAdmin(ShardAdminResponse { payload })),
      },
      Err(message) => RaftKvResponse {
        op: Some(Op::Error(ErrorResponse {
          message,
          leader_id: String::new(),
        })),
      },
    }
  })
}
