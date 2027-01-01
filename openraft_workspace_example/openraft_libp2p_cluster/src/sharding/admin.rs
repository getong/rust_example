use std::{
  collections::{BTreeMap, BTreeSet},
  time::Duration,
};

use futures::{FutureExt, StreamExt, future::BoxFuture};
use openraft::{BasicNode, async_runtime::WatchReceiver};
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use super::{MigrationKind, MigrationTask, ShardTopology, routing::route_to_physical_group};
use crate::{
  GroupHandle, GroupId, GroupRegistry, NodeId, groups,
  network::{
    coordination::MembershipView, openraft_dispatcher::wait_for_join_member_rpc,
    transport::Libp2pNetworkFactory,
  },
  proto::raft_kv::{
    ErrorResponse, RaftKvRequest, RaftKvResponse, ShardAdminRequest, ShardAdminResponse,
    raft_kv_request::Op as KvRequestOp, raft_kv_response::Op as KvResponseOp,
  },
  store::ensure_linearizable_read,
  types_kv::{
    KvPair, MIGRATION_REJECTED_RESPONSE, MigrationEntry, RANGE_FENCED_RESPONSE, RangeFence,
    Request as KvWriteRequest, SHARD_TOPOLOGY_KEY, SHARD_TOPOLOGY_VERSION_KEY,
  },
};

const DEFAULT_EXPORT_MAX_ENTRIES: usize = 200;
const DEFAULT_EXPORT_MAX_BYTES: usize = 1024 * 1024;
const MEMBERSHIP_CATCH_UP_SLICE_MS: u64 = 1_500;

fn admin_timeout(method: &str) -> Duration {
  Duration::from_secs(if method == "cutover_range" { 300 } else { 5 })
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct SplitPointRequest {
  pub start: Option<String>,
  pub end: Option<String>,
  #[serde(default)]
  pub by_bytes: bool,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct SplitPointResponse {
  pub count: u64,
  #[serde(default)]
  pub bytes: u64,
  pub split_key: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct ListPrefixSliceRequest {
  pub group_id: GroupId,
  pub collection: GroupId,
  pub start: Option<String>,
  pub end: Option<String>,
  pub prefix: String,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct ListPrefixSliceResponse {
  pub entries: Vec<KvPair>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct TopologyCasRequest {
  pub expected_version: u64,
  pub topology: ShardTopology,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct SchedulingPolicyRequest {
  pub expected_version: u64,
  pub migration_policy: super::scheduling::MigrationPolicy,
  pub scheduling_policy: super::scheduling::SchedulingPolicy,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct TopologyCasResponse {
  pub applied: bool,
  pub version: u64,
  pub topology: ShardTopology,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct ExportRangeRequest {
  pub start: Option<String>,
  pub end: Option<String>,
  #[serde(default)]
  pub after: Option<String>,
  #[serde(default)]
  pub max_entries: Option<usize>,
  #[serde(default)]
  pub max_bytes: Option<usize>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct ExportRangeResponse {
  pub entries: Vec<KvPair>,
  pub done: bool,
  pub next_after: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct ImportBatchRequest {
  pub start: Option<String>,
  pub end: Option<String>,
  pub clear_range: bool,
  pub entries: Vec<KvPair>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct ImportBatchResponse {
  pub written: usize,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct CutoverRangeRequest {
  pub fence_id: String,
  pub target_group: GroupId,
  pub start: Option<String>,
  pub end: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct CutoverRangeResponse {
  pub copied: usize,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct PrepareImportRequest {
  range: RangeFence,
  attempt: u64,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct PrepareImportResponse {
  sealed: bool,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct MigrationBatchRequest {
  id: String,
  attempt: u64,
  batch_seq: u64,
  entries: Vec<MigrationEntry>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
struct SealImportRequest {
  id: String,
  attempt: u64,
  batches: u64,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub(crate) struct CompleteMigrationRequest {
  pub id: String,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct DeleteRangeAdminRequest {
  pub start: Option<String>,
  pub end: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct MigrateMembershipRequest {
  pub target_replicas: BTreeMap<NodeId, BasicNode>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct MigrateMembershipResponse {
  pub ok: bool,
  pub voters: Vec<NodeId>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RequestSplitRequest {
  pub group_id: GroupId,
  #[serde(default)]
  pub key: Option<String>,
  #[serde(default)]
  pub target_replicas: Option<Vec<NodeId>>,
  #[serde(default)]
  pub operation_id: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RequestSplitResponse {
  pub migration_id: String,
  pub source_group: GroupId,
  pub target_group: GroupId,
  pub mid_key: String,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RequestMoveRequest {
  pub group_id: GroupId,
  pub target_nodes: Vec<NodeId>,
  #[serde(default)]
  pub operation_id: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RequestMoveResponse {
  pub migration_id: String,
  pub group_id: GroupId,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RequestMergeRequest {
  pub source_group: GroupId,
  pub target_group: GroupId,
  #[serde(default)]
  pub operation_id: Option<String>,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct RequestMergeResponse {
  pub migration_id: String,
  pub source_group: GroupId,
  pub target_group: GroupId,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct PingResponse {
  pub ok: bool,
}

#[derive(Debug, Serialize, serde::Deserialize)]
pub struct CompleteMigrationResponse {
  pub ok: bool,
  #[serde(default)]
  pub cleanup_bytes: Option<u64>,
}

fn operation_fingerprint(method: &str, request: &impl Serialize) -> Result<String, String> {
  let encoded = sonic_rs::to_vec(&(method, request)).map_err(|error| error.to_string())?;
  let digest = Sha256::digest(encoded);
  let mut fingerprint = String::with_capacity(digest.len() * 2);
  for byte in digest {
    use std::fmt::Write;
    write!(&mut fingerprint, "{byte:02x}").map_err(|error| error.to_string())?;
  }
  Ok(fingerprint)
}

fn committed_topology_version(raw: &str, expected: u64) -> Result<u64, String> {
  match raw.parse::<u64>() {
    Ok(version) if version == expected => Ok(version),
    _ => Err("invalid committed topology version; query authoritative topology".into()),
  }
}

pub fn now_unix_ms() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

fn admin_ok<T: Serialize>(value: &T) -> RaftKvResponse {
  match sonic_rs::to_string(value) {
    Ok(payload) => RaftKvResponse {
      op: Some(KvResponseOp::ShardAdmin(ShardAdminResponse { payload })),
    },
    Err(err) => admin_err(format!("encode admin response failed: {err}")),
  }
}

fn admin_err(message: impl Into<String>) -> RaftKvResponse {
  RaftKvResponse {
    op: Some(KvResponseOp::Error(ErrorResponse {
      message: message.into(),
      leader_id: String::new(),
    })),
  }
}

fn admin_err_with_leader(
  message: impl Into<String>,
  leader_id: impl Into<String>,
) -> RaftKvResponse {
  RaftKvResponse {
    op: Some(KvResponseOp::Error(ErrorResponse {
      message: message.into(),
      leader_id: leader_id.into(),
    })),
  }
}

fn parse_payload<T: DeserializeOwned>(payload: &str) -> Result<T, String> {
  if payload.trim().is_empty() {
    return sonic_rs::from_str("{}").map_err(|err| format!("decode empty admin payload: {err}"));
  }
  sonic_rs::from_str(payload).map_err(|err| format!("invalid admin payload: {err}"))
}

async fn parse_bulk_payload<T: DeserializeOwned + Send + 'static>(
  payload: String,
) -> Result<T, String> {
  crate::background::bulk(move || parse_payload(&payload))
    .await
    .map_err(|error| format!("bulk payload task failed: {error}"))?
}

pub(crate) fn handle_shard_admin(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  physical_group: &str,
  group: GroupHandle,
  admin: ShardAdminRequest,
) -> BoxFuture<'static, RaftKvResponse> {
  let registry = registry.clone();
  let network = network.cloned();
  let physical_group = physical_group.to_owned();
  async move {
    let timeout = admin_timeout(&admin.method);
    let request = Box::pin(handle_shard_admin_inner(
      &registry,
      network.as_ref(),
      &physical_group,
      group,
      admin,
    ));
    match super::routing::with_request_timeout(&physical_group, timeout, async {
      Ok(request.await)
    })
    .await
    {
      Ok(response) => response,
      Err(error) => admin_err(error),
    }
  }
  .boxed()
}

async fn handle_shard_admin_inner(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  physical_group: &str,
  group: GroupHandle,
  admin: ShardAdminRequest,
) -> RaftKvResponse {
  if admin.method == "node_pressure" {
    return admin_ok(
      &super::pressure::node_pressure(registry, group.kv_data.primary_db().path()).await,
    );
  }
  if matches!(
    admin.method.as_str(),
    "get_topology"
      | "topology_cas"
      | "set_scheduling_policy"
      | "request_split"
      | "request_move"
      | "request_merge"
  ) && physical_group != groups::TASKS
  {
    return admin_err("topology administration requires the tasks group");
  }
  let metrics = group.raft.metrics().borrow_watched().clone();
  let view = MembershipView::from_metrics(&metrics);
  if !view.is_local_leader() {
    return match view.current_leader() {
      Some(leader) => admin_err_with_leader("forward_to_leader", leader.to_string()),
      None => admin_err("no leader available"),
    };
  }

  if admin.method == "list_prefix_page" {
    return super::pagination::handle_page(registry, network, physical_group, group, admin).await;
  }
  match admin.method.as_str() {
    "set_scheduling_policy" => {
      let req: SchedulingPolicyRequest = match parse_payload(&admin.payload) {
        Ok(request) => request,
        Err(error) => return admin_err(error),
      };
      if let Err(error) = ensure_linearizable_read(&group.raft).await {
        return admin_err(format!("linearizable read failed: {error:?}"));
      }
      let mut topology = match read_topology_for_tasks_group(registry, &group.kv_data).await {
        Ok(topology) => topology,
        Err(error) => return admin_err(error),
      };
      topology.migration_policy = req.migration_policy;
      topology.scheduling_policy = req.scheduling_policy;
      handle_topology_cas(
        registry,
        &group,
        TopologyCasRequest {
          expected_version: req.expected_version,
          topology,
        },
      )
      .await
    }
    "activate_import" => {
      let req: CompleteMigrationRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let Some(network) = network else {
        return admin_err("activate_import requires network transport");
      };
      let topology: ShardTopology = match call_group_admin(
        registry,
        network,
        groups::TASKS,
        "get_topology",
        &sonic_rs::json!({}),
      )
      .await
      {
        Ok(topology) => topology,
        Err(err) => return admin_err(err),
      };
      if !topology
        .pending_cleanup
        .iter()
        .any(|task| task.id == req.id && task.target_group == physical_group)
      {
        return admin_err("import activation is not pending");
      }
      match group
        .raft
        .client_write(KvWriteRequest::ActivateRangeImport { id: req.id })
        .await
      {
        Ok(resp) if resp.data.value.as_deref() != Some(MIGRATION_REJECTED_RESPONSE) => {
          admin_ok(&PingResponse { ok: true })
        }
        Ok(_) => admin_err("import activation rejected"),
        Err(err) => admin_err(format!("activate import client_write failed: {err:?}")),
      }
    }
    "prepare_import" => {
      let req: PrepareImportRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let Some(network) = network else {
        return admin_err("prepare_import requires network transport");
      };
      let topology: ShardTopology = match call_group_admin(
        registry,
        network,
        groups::TASKS,
        "get_topology",
        &sonic_rs::json!({}),
      )
      .await
      {
        Ok(topology) => topology,
        Err(err) => return admin_err(err),
      };
      if !topology.migrations.iter().any(|task| {
        task.id == req.range.id
          && task.target_group == physical_group
          && task.start == req.range.start
          && task.end == req.range.end
          && matches!(task.kind, MigrationKind::Split | MigrationKind::Merge)
      }) {
        return admin_err("range import is no longer pending");
      }
      match group
        .raft
        .client_write(KvWriteRequest::PrepareRangeImport {
          range: req.range,
          attempt: req.attempt,
        })
        .await
      {
        Ok(resp) if resp.data.value.as_deref() != Some(MIGRATION_REJECTED_RESPONSE) => {
          admin_ok(&PrepareImportResponse {
            sealed: resp.data.value.as_deref() == Some("sealed"),
          })
        }
        Ok(_) => admin_err("migration import attempt rejected"),
        Err(err) => admin_err(format!("prepare import client_write failed: {err:?}")),
      }
    }
    "import_migration_batch" => {
      let req: MigrationBatchRequest = match parse_bulk_payload(admin.payload).await {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let written = req.entries.len();
      match group
        .raft
        .client_write(KvWriteRequest::ImportMigrationBatch {
          id: req.id,
          attempt: req.attempt,
          batch_seq: req.batch_seq,
          entries: req.entries,
        })
        .await
      {
        Ok(resp) if resp.data.value.as_deref() != Some(MIGRATION_REJECTED_RESPONSE) => {
          admin_ok(&ImportBatchResponse { written })
        }
        Ok(_) => admin_err("migration import attempt rejected"),
        Err(err) => admin_err(format!("migration batch client_write failed: {err:?}")),
      }
    }
    "seal_import" => {
      let req: SealImportRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      match group
        .raft
        .client_write(KvWriteRequest::SealRangeImport {
          id: req.id,
          attempt: req.attempt,
          batches: req.batches,
        })
        .await
      {
        Ok(resp) if resp.data.value.as_deref() != Some(MIGRATION_REJECTED_RESPONSE) => {
          admin_ok(&PingResponse { ok: true })
        }
        Ok(_) => admin_err("migration import attempt rejected"),
        Err(err) => admin_err(format!("seal import client_write failed: {err:?}")),
      }
    }
    "complete_migration" => {
      let req: CompleteMigrationRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let Some(network) = network else {
        return admin_err("complete_migration requires network transport");
      };
      let topology: ShardTopology = match call_group_admin(
        registry,
        network,
        groups::TASKS,
        "get_topology",
        &sonic_rs::json!({}),
      )
      .await
      {
        Ok(topology) => topology,
        Err(err) => return admin_err(err),
      };
      let cleanup = topology
        .pending_cleanup
        .iter()
        .find(|task| task.id == req.id && task.source_group == physical_group);
      let Some(cleanup) = cleanup else {
        return admin_err("migration cleanup is not pending");
      };
      let cleanup_bytes = group
        .kv_data
        .user_range_size_stats(&cleanup.start, &cleanup.end, false)
        .await
        .ok()
        .map(|(_, bytes, _)| bytes);
      match group
        .raft
        .client_write(KvWriteRequest::CompleteRangeMigration { id: req.id })
        .await
      {
        Ok(resp) if resp.data.value.as_deref() != Some(MIGRATION_REJECTED_RESPONSE) => {
          admin_ok(&CompleteMigrationResponse {
            ok: true,
            cleanup_bytes,
          })
        }
        Ok(_) => admin_err("migration cleanup rejected"),
        Err(err) => admin_err(format!("migration cleanup client_write failed: {err:?}")),
      }
    }
    "ping" => admin_ok(&PingResponse { ok: true }),
    "get_topology" => {
      if let Err(err) = ensure_linearizable_read(&group.raft).await {
        return admin_err(format!("linearizable read failed: {err:?}"));
      }
      match read_topology_for_tasks_group(registry, &group.kv_data).await {
        Ok(topology) => admin_ok(&topology),
        Err(err) => admin_err(err),
      }
    }
    "list_prefix_slice" => {
      let req: ListPrefixSliceRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      if let Err(err) = ensure_linearizable_read(&group.raft).await {
        return admin_err(format!("linearizable read failed: {err:?}"));
      }
      let topology = match network {
        Some(network) => super::routing::refresh_topology_from_remote(registry, network).await,
        None => registry.shard_topology().map(|t| (*t).clone()),
      };
      let Some(topology) = topology else {
        return admin_err("list_prefix_slice retry: shard topology unavailable");
      };
      let owned = topology
        .groups
        .get(&req.group_id)
        .filter(|spec| {
          spec.collection == req.collection && spec.start == req.start && spec.end == req.end
        })
        .map(|spec| (spec.start.clone(), spec.end.clone()));
      let Some(owned) = owned else {
        return admin_err("list_prefix_slice retry: shard bounds changed");
      };
      let fences: Vec<RangeFence> = group
        .kv_data
        .read_applied_value(crate::types_kv::RANGE_FENCE_STATE_KEY)
        .await
        .ok()
        .flatten()
        .and_then(|raw| sonic_rs::from_str(&raw).ok())
        .unwrap_or_default();
      if fences
        .iter()
        .any(|fence| crate::types_kv::bounds_overlap(&fence.start, &fence.end, &owned.0, &owned.1))
      {
        return admin_err("list_prefix_slice retry: local range fence overlaps owned range");
      }
      match group.kv_data.entries_with_prefix(req.prefix.clone()).await {
        Ok(entries) => {
          let entries = entries
            .into_iter()
            .filter(|(key, _)| {
              !key.starts_with(crate::types_kv::INTERNAL_KEY_PREFIX)
                && crate::types_kv::key_in_bounds(key, &owned.0, &owned.1)
            })
            .map(|(key, value)| KvPair { key, value })
            .collect();
          admin_ok(&ListPrefixSliceResponse { entries })
        }
        Err(err) => admin_err(format!("read rocksdb kv failed: {err}")),
      }
    }
    "topology_cas" => {
      let req: TopologyCasRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      if let Err(err) = ensure_linearizable_read(&group.raft).await {
        return admin_err(format!("linearizable read failed: {err:?}"));
      }
      handle_topology_cas(registry, &group, req).await
    }
    "split_point" => {
      let req: SplitPointRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      if let Err(err) = ensure_linearizable_read(&group.raft).await {
        return admin_err(format!("linearizable read failed: {err:?}"));
      }
      match group
        .kv_data
        .user_range_size_stats(&req.start, &req.end, req.by_bytes)
        .await
      {
        Ok((count, bytes, split_key)) => admin_ok(&SplitPointResponse {
          count,
          bytes,
          split_key,
        }),
        Err(err) => admin_err(format!("split_point failed: {err}")),
      }
    }
    "export_range" => {
      let req: ExportRangeRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      if let Err(err) = ensure_linearizable_read(&group.raft).await {
        return admin_err(format!("linearizable read failed: {err:?}"));
      }
      let max_entries = req
        .max_entries
        .unwrap_or(DEFAULT_EXPORT_MAX_ENTRIES)
        .clamp(1, 1_000);
      let max_bytes = req
        .max_bytes
        .unwrap_or(DEFAULT_EXPORT_MAX_BYTES)
        .clamp(64 * 1024, 2 * 1024 * 1024);
      match group
        .kv_data
        .entries_in_range(req.start, req.end, req.after, max_entries, max_bytes)
        .await
      {
        Ok((entries, done)) => {
          let next_after = if done {
            None
          } else {
            entries.last().map(|(k, _)| k.clone())
          };
          let pairs = entries
            .into_iter()
            .map(|(key, value)| KvPair { key, value })
            .collect();
          admin_ok(&ExportRangeResponse {
            entries: pairs,
            done,
            next_after,
          })
        }
        Err(err) => admin_err(format!("export_range failed: {err}")),
      }
    }
    "import_batch" => {
      let req: ImportBatchRequest = match parse_bulk_payload(admin.payload).await {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let written = req
        .entries
        .iter()
        .filter(|entry| {
          !entry.key.starts_with('\0')
            && crate::types_kv::key_in_bounds(&entry.key, &req.start, &req.end)
        })
        .count();
      let entries: Vec<KvPair> = req
        .entries
        .into_iter()
        .filter(|entry| {
          !entry.key.starts_with('\0')
            && crate::types_kv::key_in_bounds(&entry.key, &req.start, &req.end)
        })
        .collect();
      match group
        .raft
        .client_write(KvWriteRequest::ApplyRange {
          start: req.start,
          end: req.end,
          clear_range: req.clear_range,
          entries,
        })
        .await
      {
        Ok(resp) => {
          if resp.data.value.as_deref() == Some(RANGE_FENCED_RESPONSE) {
            return admin_err("target range is fenced against import");
          }
          admin_ok(&ImportBatchResponse { written })
        }
        Err(err) => admin_err(format!("import_batch client_write failed: {err:?}")),
      }
    }
    "cutover_range" => {
      let req: CutoverRangeRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let Some(network) = network else {
        return admin_err("cutover_range requires network transport");
      };
      match Box::pin(execute_cutover_range(
        registry,
        network,
        physical_group,
        &group,
        req,
      ))
      .await
      {
        Ok(copied) => admin_ok(&CutoverRangeResponse { copied }),
        Err(err) => admin_err(err),
      }
    }
    "delete_range" => {
      let req: DeleteRangeAdminRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      match group
        .raft
        .client_write(KvWriteRequest::DeleteRange {
          start: req.start,
          end: req.end,
        })
        .await
      {
        Ok(_) => admin_ok(&PingResponse { ok: true }),
        Err(err) => admin_err(format!("delete_range failed: {err:?}")),
      }
    }
    "migrate_membership" => {
      let req: MigrateMembershipRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let Some(network) = network else {
        return admin_err("migrate_membership requires network transport");
      };
      match execute_migrate_membership(network, group, req).await {
        Ok(response) => admin_ok(&response),
        Err(err) => admin_err(err),
      }
    }
    "request_split" => {
      let req: RequestSplitRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      let Some(network) = network else {
        return admin_err("request_split requires network transport");
      };
      match request_split_topology(registry, network, &group, req).await {
        Ok(response) => admin_ok(&response),
        Err(err) => admin_err(err),
      }
    }
    "request_move" => {
      let req: RequestMoveRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      match request_move_topology(registry, network, &group, req).await {
        Ok(response) => admin_ok(&response),
        Err(err) => admin_err(err),
      }
    }
    "request_merge" => {
      let req: RequestMergeRequest = match parse_payload(&admin.payload) {
        Ok(req) => req,
        Err(err) => return admin_err(err),
      };
      match request_merge_topology(registry, &group, req).await {
        Ok(response) => admin_ok(&response),
        Err(err) => admin_err(err),
      }
    }
    other => admin_err(format!("unknown shard admin method={other}")),
  }
}

pub(crate) async fn read_topology_for_tasks_group(
  registry: &GroupRegistry,
  kv_data: &crate::store::KvData,
) -> Result<ShardTopology, String> {
  let (raw, version_raw) = kv_data
    .read_applied_pair(SHARD_TOPOLOGY_KEY, SHARD_TOPOLOGY_VERSION_KEY)
    .await
    .map_err(|err| format!("read shard topology failed: {err}"))?;
  let stored_version = version_raw
    .as_deref()
    .map(str::parse::<u64>)
    .transpose()
    .map_err(|err| format!("parse shard topology version: {err}"))?
    .unwrap_or(0);

  if let Some(raw) = raw {
    let mut topology: ShardTopology = sonic_rs::from_str(&raw)
      .map_err(|err| format!("decode stored shard topology failed: {err}"))?;
    topology.version = stored_version;
    return Ok(topology);
  }

  let layout = registry
    .layout()
    .ok_or_else(|| "shard layout missing on cluster".to_string())?;
  Ok(ShardTopology::from_layout(layout))
}

async fn handle_topology_cas(
  registry: &GroupRegistry,
  group: &GroupHandle,
  mut req: TopologyCasRequest,
) -> RaftKvResponse {
  let Some(layout) = registry.layout() else {
    return admin_err("missing shard layout");
  };
  let current = match read_topology_for_tasks_group(registry, &group.kv_data).await {
    Ok(current) => current,
    Err(err) => return admin_err(err),
  };
  if !req
    .topology
    .placement_nodes
    .iter()
    .map(|(node, _)| node)
    .take(current.placement_nodes.len())
    .eq(current.placement_nodes.iter().map(|(node, _)| node))
  {
    return admin_err("jump hash node slots must be append-only");
  }
  if !current
    .retired_groups
    .is_subset(&req.topology.retired_groups)
  {
    return admin_err("retired groups must be append-only");
  }
  if let Err(err) = req.topology.validate(layout) {
    return admin_err(format!("invalid shard topology: {err}"));
  }
  let expected_version = req.expected_version;
  let Some(next_version) = expected_version.checked_add(1) else {
    return admin_err("topology version exhausted");
  };
  req.topology.version = next_version;
  let encoded = match sonic_rs::to_string(&req.topology) {
    Ok(encoded) => encoded,
    Err(err) => return admin_err(format!("encode topology for CAS failed: {err}")),
  };
  match group
    .raft
    .client_write(KvWriteRequest::ShardTopologyCas {
      expected_version,
      data: encoded,
    })
    .await
  {
    Ok(resp) => {
      if let Some(applied_version) = resp.data.value {
        let version = match committed_topology_version(&applied_version, next_version) {
          Ok(version) => version,
          Err(error) => return admin_err(error),
        };
        let mut topology = req.topology;
        topology.version = version;
        registry.set_shard_topology(topology.clone());
        admin_ok(&TopologyCasResponse {
          applied: true,
          version,
          topology,
        })
      } else {
        metrics::counter!("topology_cas_conflict_total").increment(1);
        match read_topology_for_tasks_group(registry, &group.kv_data).await {
          Ok(current) => admin_ok(&TopologyCasResponse {
            applied: false,
            version: current.version,
            topology: current,
          }),
          Err(err) => admin_err(err),
        }
      }
    }
    Err(err) => admin_err(format!("topology CAS client_write failed: {err:?}")),
  }
}

pub(crate) async fn call_group_admin<T: DeserializeOwned>(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  physical_group: &str,
  method: &str,
  payload: &impl Serialize,
) -> Result<T, String> {
  super::routing::with_request_timeout(
    physical_group,
    admin_timeout(method),
    Box::pin(call_group_admin_inner(
      registry,
      network,
      physical_group,
      method,
      payload,
    )),
  )
  .await
}

async fn call_group_admin_inner<T: DeserializeOwned>(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  physical_group: &str,
  method: &str,
  payload: &impl Serialize,
) -> Result<T, String> {
  let payload_str = sonic_rs::to_string(payload)
    .map_err(|err| format!("encode {method} admin request failed: {err}"))?;
  let request = RaftKvRequest {
    group_id: physical_group.to_string(),
    local_physical: false,
    op: Some(KvRequestOp::ShardAdmin(ShardAdminRequest {
      method: method.to_string(),
      payload: payload_str,
    })),
  };
  let deadline = std::time::Instant::now() + Duration::from_secs(5);
  loop {
    let result = match route_to_physical_group(registry, Some(network), None, request.clone()).await
    {
      Ok((_, response)) => match response.op {
        Some(KvResponseOp::ShardAdmin(admin)) => sonic_rs::from_str(&admin.payload)
          .map_err(|err| format!("decode {method} admin response failed: {err}")),
        Some(KvResponseOp::Error(error)) => Err(if error.leader_id.is_empty() {
          error.message
        } else {
          format!("{} (leader {})", error.message, error.leader_id)
        }),
        other => Err(format!(
          "unexpected response to shard admin {method}: {other:?}"
        )),
      },
      Err(err) => Err(err),
    };
    match result {
      Ok(value) => return Ok(value),
      Err(err) => {
        if !is_transient_admin_error(&err) || std::time::Instant::now() >= deadline {
          return Err(err);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
      }
    }
  }
}

pub(crate) fn is_transient_admin_error(message: &str) -> bool {
  let lower = message.to_ascii_lowercase();
  [
    "forward_to_leader",
    "no leader available",
    "not the leader",
    "not hosted locally",
    "unavailable",
    "dial backoff",
    "circuit open",
    "linearizable read failed",
    "quorumnotenough",
    "topology cas retries exhausted",
    "topology cas write failed",
    "client_write failed",
    "timed out",
    "timeout",
    "rpc error",
    "network error",
    "unreachable",
    "list_prefix_slice retry",
    "shard topology range not found",
  ]
  .iter()
  .any(|needle| lower.contains(needle))
}

pub(crate) async fn cas_topology<F>(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  max_attempts: usize,
  mut mutate: F,
) -> Result<ShardTopology, String>
where
  F: FnMut(&ShardTopology) -> Result<ShardTopology, String>,
{
  let mut last_err = "topology CAS did not run".to_string();
  for attempt in 0 .. max_attempts {
    let current = match call_group_admin::<ShardTopology>(
      registry,
      network,
      groups::TASKS,
      "get_topology",
      &sonic_rs::json!({}),
    )
    .await
    {
      Ok(topology) => topology,
      Err(err) => {
        last_err = err;
        tokio::time::sleep(Duration::from_millis(50)).await;
        continue;
      }
    };
    registry.set_shard_topology(current.clone());
    let mut next = match mutate(&current) {
      Ok(next) => next,
      Err(err) => return Err(err),
    };
    next.version = current.version;
    if next == current {
      return Ok(current);
    }
    current.next_version()?;
    match call_group_admin::<TopologyCasResponse>(
      registry,
      network,
      groups::TASKS,
      "topology_cas",
      &TopologyCasRequest {
        expected_version: current.version,
        topology: next,
      },
    )
    .await
    {
      Ok(resp) if resp.applied => {
        registry.set_shard_topology(resp.topology.clone());
        return Ok(resp.topology);
      }
      Ok(resp) => {
        metrics::counter!("topology_cas_conflict_total").increment(1);
        last_err = format!("topology CAS conflict at version {}", resp.version);
        registry.set_shard_topology(resp.topology);
      }
      Err(err) => {
        last_err = err;
      }
    }
    let backoff = 30u64.saturating_mul(1u64 << attempt.min(5));
    tokio::time::sleep(Duration::from_millis(backoff)).await;
  }
  Err(format!("topology CAS retries exhausted: {last_err}"))
}

pub(crate) fn candidate_nodes(
  registry: &GroupRegistry,
  topology: &ShardTopology,
) -> BTreeMap<NodeId, BasicNode> {
  let mut candidates = registry
    .layout()
    .map(|layout| layout.nodes())
    .unwrap_or_default();
  candidates.extend(topology.placement_nodes.iter().cloned());
  for group in topology.groups.values() {
    for (nid, node) in &group.replicas {
      candidates
        .entry(nid.clone())
        .or_insert_with(|| node.clone());
    }
  }
  candidates
}

pub(crate) fn select_split_target_replicas(
  candidates: &BTreeMap<NodeId, BasicNode>,
  topology: &ShardTopology,
  collection: &str,
  source_group: &str,
  rf: usize,
) -> BTreeMap<NodeId, BasicNode> {
  select_split_target_replicas_with_pressure(
    candidates,
    topology,
    collection,
    source_group,
    rf,
    &BTreeMap::new(),
  )
}

pub(super) fn select_split_target_replicas_with_pressure(
  candidates: &BTreeMap<NodeId, BasicNode>,
  topology: &ShardTopology,
  collection: &str,
  source_group: &str,
  rf: usize,
  pressure: &BTreeMap<NodeId, super::pressure::NodePressure>,
) -> BTreeMap<NodeId, BasicNode> {
  let mut global_load: BTreeMap<NodeId, usize> =
    candidates.keys().map(|k| (k.clone(), 0)).collect();
  let mut collection_load: BTreeMap<NodeId, usize> =
    candidates.keys().map(|k| (k.clone(), 0)).collect();
  let mut already_in_source = BTreeSet::new();
  for (gid, group) in &topology.groups {
    for nid in group.replicas.keys() {
      *global_load.entry(nid.clone()).or_default() += 1;
      if group.collection == collection {
        *collection_load.entry(nid.clone()).or_default() += 1;
      }
      if gid == source_group {
        already_in_source.insert(nid.clone());
      }
    }
  }
  let mut ordered: Vec<&NodeId> = candidates.keys().collect();
  let ranks: BTreeMap<_, _> = super::placement::replica_order(topology, source_group, candidates)
    .into_iter()
    .enumerate()
    .map(|(rank, node)| (node, rank))
    .collect();
  ordered.sort_by_key(|nid| {
    (
      pressure
        .get(*nid)
        .map(super::pressure::NodePressure::rank)
        .unwrap_or((1000, u64::MAX)),
      collection_load.get(*nid).copied().unwrap_or(0),
      global_load.get(*nid).copied().unwrap_or(0),
      already_in_source.contains(*nid) as usize,
      ranks.get(*nid).copied().unwrap_or(usize::MAX),
      (*nid).clone(),
    )
  });
  ordered
    .into_iter()
    .take(rf.max(1))
    .filter_map(|nid| candidates.get(nid).map(|node| (nid.clone(), node.clone())))
    .collect()
}

pub(crate) async fn split_mid_key(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  topology: &ShardTopology,
  source_group: &str,
  explicit_key: Option<String>,
) -> Result<String, String> {
  let source = topology
    .groups
    .get(source_group)
    .ok_or_else(|| format!("unknown source_group={source_group}"))?;
  if source_group == groups::TASKS || source.collection == groups::TASKS {
    return Err("tasks group cannot be split".to_string());
  }
  if let Some(key) = explicit_key {
    if key.starts_with('\0') {
      return Err("split key cannot start with '\\0'".to_string());
    }
    let above_start = source.start.as_deref().is_none_or(|s| key.as_str() > s);
    let below_end = source.end.as_deref().is_none_or(|e| key.as_str() < e);
    if !above_start || !below_end {
      return Err(format!(
        "split key {key:?} must be strictly inside ({:?}, {:?})",
        source.start, source.end
      ));
    }
    return Ok(key);
  }
  let stats: SplitPointResponse = call_group_admin(
    registry,
    network,
    source_group,
    "split_point",
    &SplitPointRequest {
      start: source.start.clone(),
      end: source.end.clone(),
      by_bytes: false,
    },
  )
  .await?;
  stats
    .split_key
    .ok_or_else(|| format!("group {source_group} has too few keys to split"))
}

pub(crate) fn build_split_migration_with_mid(
  topology: &ShardTopology,
  source_group: &str,
  mid_key: String,
  explicit_targets: Option<Vec<NodeId>>,
  candidates: &BTreeMap<NodeId, BasicNode>,
) -> Result<MigrationTask, String> {
  let source = topology
    .groups
    .get(source_group)
    .ok_or_else(|| format!("unknown source_group={source_group}"))?;
  if source.collection == groups::TASKS
    || mid_key.starts_with('\0')
    || source
      .start
      .as_deref()
      .is_some_and(|start| mid_key.as_str() <= start)
    || source
      .end
      .as_deref()
      .is_some_and(|end| mid_key.as_str() >= end)
  {
    return Err("split key must be strictly inside the source range".into());
  }
  let rf = source.replicas.len();
  let target_replicas = match explicit_targets {
    Some(nodes) => {
      if nodes.is_empty() {
        return Err("target_replicas cannot be empty".to_string());
      }
      let mut map = BTreeMap::new();
      for nid in nodes {
        let node = candidates
          .get(&nid)
          .ok_or_else(|| format!("unknown target node {nid}"))?;
        map.insert(nid, node.clone());
      }
      map
    }
    None => {
      select_split_target_replicas(candidates, topology, &source.collection, source_group, rf)
    }
  };
  if target_replicas.is_empty() {
    return Err("selected target_replicas is empty".to_string());
  }

  let mut seq = topology.next_group_seq.max(1);
  let mut target_group = format!("{}-s{:x}", source.collection, seq);
  while topology.groups.contains_key(&target_group)
    || topology.is_collection(&target_group)
    || topology.retired_groups.contains(&target_group)
  {
    seq = seq
      .checked_add(1)
      .ok_or_else(|| "shard sequence exhausted".to_string())?;
    target_group = format!("{}-s{:x}", source.collection, seq);
  }
  let migration_id = format!("mig-{seq}");
  Ok(MigrationTask {
    id: migration_id,
    kind: MigrationKind::Split,
    source_group: source_group.to_string(),
    target_group,
    collection: source.collection.clone(),
    start: Some(mid_key),
    end: source.end.clone(),
    target_replicas,
    source_replicas: source.replicas.clone(),
    generation: topology.next_version()?,
    phase: Default::default(),
    last_error: None,
    operation_id: None,
    operation_fingerprint: None,
    created_unix_ms: now_unix_ms(),
  })
}

pub(crate) async fn request_split_topology(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  group: &GroupHandle,
  req: RequestSplitRequest,
) -> Result<RequestSplitResponse, String> {
  if req.group_id == groups::TASKS {
    return Err("tasks group cannot be split".to_string());
  }
  let fingerprint = operation_fingerprint("split", &req)?;
  const MAX_ATTEMPTS: usize = 20;
  for attempt in 0 .. MAX_ATTEMPTS {
    if let Err(err) = ensure_linearizable_read(&group.raft).await {
      if attempt + 1 >= MAX_ATTEMPTS {
        return Err(format!("linearizable read failed: {err:?}"));
      }
      tokio::time::sleep(Duration::from_millis(150)).await;
      continue;
    }
    let current = read_topology_for_tasks_group(registry, &group.kv_data).await?;
    if let Some(previous) = current.replay_operation(req.operation_id.as_deref(), |task| {
      task.operation_fingerprint.as_deref() == Some(&fingerprint)
    })? {
      return Ok(RequestSplitResponse {
        migration_id: previous.id,
        source_group: previous.source_group,
        target_group: previous.target_group,
        mid_key: previous.start.ok_or("recorded split key missing")?,
      });
    }
    let mid_key =
      split_mid_key(registry, network, &current, &req.group_id, req.key.clone()).await?;
    let mut next = current.clone();
    let candidates = candidate_nodes(registry, &current);
    let mut migration = build_split_migration_with_mid(
      &current,
      &req.group_id,
      mid_key.clone(),
      req.target_replicas.clone(),
      &candidates,
    )?;
    migration.operation_id = req.operation_id.clone();
    migration.operation_fingerprint = req.operation_id.as_ref().map(|_| fingerprint.clone());
    if let Err(error) = current.can_enqueue(&migration) {
      if attempt + 1 >= MAX_ATTEMPTS {
        return Err(error);
      }
      tokio::time::sleep(Duration::from_millis(150)).await;
      continue;
    }
    validate_manual_target_pressure(registry, Some(network), &current, &migration).await?;
    next.next_group_seq = seq_after_migration(&current, &migration);
    next.next_group_seq = next.next_group_seq.max(1);
    next.migrations.push(migration.clone());
    next
      .validate(
        registry
          .layout()
          .ok_or_else(|| "missing shard layout".to_string())?,
      )
      .map_err(|err| format!("invalid topology after split request: {err}"))?;

    let mut to_write = next.clone();
    to_write.version = current.next_version()?;
    let encoded =
      sonic_rs::to_string(&to_write).map_err(|err| format!("encode topology failed: {err}"))?;
    match group
      .raft
      .client_write(KvWriteRequest::ShardTopologyCas {
        expected_version: current.version,
        data: encoded,
      })
      .await
    {
      Ok(resp) => {
        if let Some(v) = resp.data.value {
          let version = committed_topology_version(&v, to_write.version)?;
          let mut committed = to_write.clone();
          committed.version = version;
          registry.set_shard_topology(committed);
          return Ok(RequestSplitResponse {
            migration_id: migration.id,
            source_group: migration.source_group,
            target_group: migration.target_group,
            mid_key,
          });
        }
        metrics::counter!("topology_cas_conflict_total").increment(1);
      }
      Err(err) => return Err(format!("topology CAS write failed: {err:?}")),
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
  }
  Err("topology CAS retries exhausted while requesting split".to_string())
}

pub(crate) fn build_move_task(
  registry: &GroupRegistry,
  topology: &ShardTopology,
  group_id: &str,
  target_nodes: &[NodeId],
) -> Result<MigrationTask, String> {
  let group = topology
    .groups
    .get(group_id)
    .ok_or_else(|| format!("unknown group_id={group_id}"))?;
  if group_id == groups::TASKS || group.collection == groups::TASKS {
    return Err("tasks group replicas cannot be moved".to_string());
  }
  if target_nodes.is_empty() {
    return Err("target_nodes cannot be empty".to_string());
  }
  let candidates = candidate_nodes(registry, topology);
  let mut target_replicas = BTreeMap::new();
  for nid in target_nodes {
    let node = candidates
      .get(nid)
      .ok_or_else(|| format!("unknown target node {nid}"))?;
    target_replicas.insert(nid.clone(), node.clone());
  }
  if target_replicas.keys().eq(group.replicas.keys()) {
    return Err(format!(
      "target replicas already match current replicas for {group_id}"
    ));
  }
  let seq = topology.next_group_seq.max(1);
  Ok(MigrationTask {
    id: format!("mig-{seq}"),
    kind: MigrationKind::Move,
    source_group: group_id.to_string(),
    target_group: group_id.to_string(),
    collection: group.collection.clone(),
    start: group.start.clone(),
    end: group.end.clone(),
    target_replicas,
    source_replicas: group.replicas.clone(),
    generation: topology.next_version()?,
    phase: Default::default(),
    last_error: None,
    operation_id: None,
    operation_fingerprint: None,
    created_unix_ms: now_unix_ms(),
  })
}

pub(crate) async fn request_move_topology(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  group: &GroupHandle,
  req: RequestMoveRequest,
) -> Result<RequestMoveResponse, String> {
  let fingerprint = operation_fingerprint("move", &req)?;
  let task = enqueue_migration(
    registry,
    network,
    group,
    req.operation_id.as_deref(),
    &fingerprint,
    |current| build_move_task(registry, current, &req.group_id, &req.target_nodes),
  )
  .await?;
  Ok(RequestMoveResponse {
    migration_id: task.id,
    group_id: task.target_group,
  })
}

async fn request_merge_topology(
  registry: &GroupRegistry,
  group: &GroupHandle,
  req: RequestMergeRequest,
) -> Result<RequestMergeResponse, String> {
  let fingerprint = operation_fingerprint("merge", &req)?;
  let task = enqueue_migration(
    registry,
    None,
    group,
    req.operation_id.as_deref(),
    &fingerprint,
    |current| super::merge::build_merge_task(current, &req.source_group, &req.target_group),
  )
  .await?;
  Ok(RequestMergeResponse {
    migration_id: task.id,
    source_group: task.source_group,
    target_group: task.target_group,
  })
}

async fn enqueue_migration(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  group: &GroupHandle,
  operation_id: Option<&str>,
  fingerprint: &str,
  build: impl Fn(&ShardTopology) -> Result<MigrationTask, String>,
) -> Result<MigrationTask, String> {
  const MAX_ATTEMPTS: usize = 20;
  for attempt in 0 .. MAX_ATTEMPTS {
    if let Err(err) = ensure_linearizable_read(&group.raft).await {
      if attempt + 1 >= MAX_ATTEMPTS {
        return Err(format!("linearizable read failed: {err:?}"));
      }
      tokio::time::sleep(Duration::from_millis(150)).await;
      continue;
    }
    let current = read_topology_for_tasks_group(registry, &group.kv_data).await?;
    if let Some(previous) = current.replay_operation(operation_id, |task| {
      task.operation_fingerprint.as_deref() == Some(fingerprint)
    })? {
      return Ok(previous);
    }
    let mut task = build(&current)?;
    task.operation_id = operation_id.map(str::to_owned);
    task.operation_fingerprint = operation_id.map(|_| fingerprint.to_owned());
    if let Err(error) = current.can_enqueue(&task) {
      if attempt + 1 >= MAX_ATTEMPTS {
        return Err(error);
      }
      tokio::time::sleep(Duration::from_millis(150)).await;
      continue;
    }
    if matches!(task.kind, MigrationKind::Move) {
      validate_manual_target_pressure(registry, network, &current, &task).await?;
    }
    let seq = current.next_group_seq.max(1);
    task.id = format!("mig-{seq}");
    let mut next = current.clone();
    next.next_group_seq = seq.saturating_add(1);
    next.migrations.push(task.clone());
    next
      .validate(
        registry
          .layout()
          .ok_or_else(|| "missing shard layout".to_string())?,
      )
      .map_err(|err| format!("invalid topology after migration request: {err}"))?;

    let mut to_write = next.clone();
    to_write.version = current.next_version()?;
    let encoded =
      sonic_rs::to_string(&to_write).map_err(|err| format!("encode topology failed: {err}"))?;
    match group
      .raft
      .client_write(KvWriteRequest::ShardTopologyCas {
        expected_version: current.version,
        data: encoded,
      })
      .await
    {
      Ok(resp) => {
        if let Some(v) = resp.data.value {
          let version = committed_topology_version(&v, to_write.version)?;
          let mut committed = to_write.clone();
          committed.version = version;
          registry.set_shard_topology(committed);
          return Ok(task);
        }
        metrics::counter!("topology_cas_conflict_total").increment(1);
      }
      Err(err) => return Err(format!("topology CAS write failed: {err:?}")),
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
  }
  Err("topology CAS retries exhausted while requesting migration".to_string())
}

async fn validate_manual_target_pressure(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  topology: &ShardTopology,
  migration: &MigrationTask,
) -> Result<(), String> {
  let policy = &topology.scheduling_policy;
  let disk_limits = policy.min_disk_free_bytes > 0 || policy.min_disk_free_per_mille > 0;
  if !disk_limits
    && policy.max_pending_compaction_bytes == 0
    && policy.max_raft_log_growth_per_sec == 0
    && policy.max_recent_leader_changes == 0
    && policy.max_recent_leaderless_events == 0
  {
    return Ok(());
  }
  let local_group = registry
    .get(groups::TASKS)
    .ok_or("target pressure check requires the local tasks group")?;
  let local_node = local_group.raft.metrics().borrow_watched().id.clone();
  let reserve_bytes = if disk_limits {
    let network = network.ok_or("target disk pressure check requires network transport")?;
    let stats: SplitPointResponse = call_group_admin(
      registry,
      network,
      &migration.source_group,
      "split_point",
      &SplitPointRequest {
        start: migration.start.clone(),
        end: migration.end.clone(),
        by_bytes: false,
      },
    )
    .await
    .map_err(|error| format!("target disk pressure check cannot measure source range: {error}"))?;
    stats.bytes
  } else {
    0
  };
  let mut checks = Vec::new();
  for node in migration.target_replicas.keys().cloned() {
    let local_node = local_node.clone();
    let local_group = local_group.clone();
    let check = async move {
      let sample = if node == local_node {
        Some(
          super::pressure::node_pressure(registry, local_group.kv_data.primary_db().path()).await,
        )
      } else if let Some(network) = network {
        let group_id = topology
          .groups
          .iter()
          .find(|(_, group)| group.replicas.contains_key(&node))
          .map(|(group_id, _)| group_id.clone())
          .unwrap_or_else(|| groups::TASKS.to_string());
        let request = RaftKvRequest {
          group_id,
          local_physical: true,
          op: Some(KvRequestOp::ShardAdmin(ShardAdminRequest {
            method: "node_pressure".into(),
            payload: "{}".into(),
          })),
        };
        let response = tokio::time::timeout(
          Duration::from_secs(2),
          network.request_kv(node.clone(), request),
        )
        .await;
        let (sample, reason) = match response {
          Err(_) => (None, "timeout"),
          Ok(Err(error)) => {
            let error = error.to_string();
            let reason = if error.contains("unknown target") {
              "unknown_route"
            } else if error.contains("circuit") {
              "circuit_open"
            } else {
              "transport"
            };
            (None, reason)
          }
          Ok(Ok(response)) => match response.op {
            Some(KvResponseOp::ShardAdmin(response)) => (
              sonic_rs::from_str::<super::pressure::NodePressure>(&response.payload).ok(),
              "decode",
            ),
            _ => (None, "response"),
          },
        };
        if sample.is_none() {
          tracing::warn!(%node, reason, "manual target pressure probe failed");
        }
        sample
      } else {
        None
      };
      let sample = sample.ok_or_else(|| format!("target pressure unknown for node {node}"))?;
      let reserve = if matches!(migration.kind, MigrationKind::Move)
        && migration.source_replicas.contains_key(&node)
      {
        0
      } else {
        reserve_bytes
      };
      if !sample.accepts(policy, reserve) {
        return Err(format!(
          "target disk or compaction pressure rejected for node {node}"
        ));
      }
      Ok(())
    };
    checks.push(check.boxed());
  }
  let results = futures::stream::iter(checks)
    .buffer_unordered(8)
    .collect::<Vec<Result<(), String>>>()
    .await;
  for result in results {
    result?;
  }
  Ok(())
}

async fn execute_cutover_range(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  physical_group: &str,
  group: &GroupHandle,
  req: CutoverRangeRequest,
) -> Result<usize, String> {
  let _guard = group
    .migration_fence
    .clone()
    .try_lock_owned()
    .map_err(|_| "range migration is already in progress".to_string())?;
  let topology: ShardTopology = call_group_admin(
    registry,
    network,
    groups::TASKS,
    "get_topology",
    &sonic_rs::json!({}),
  )
  .await?;
  if !topology.migrations.iter().any(|task| {
    task.id == req.fence_id
      && task.source_group == physical_group
      && matches!(task.kind, MigrationKind::Split | MigrationKind::Merge)
      && task.target_group == req.target_group
      && task.start == req.start
      && task.end == req.end
  }) {
    return Err("range migration is no longer pending".into());
  }
  let range = RangeFence {
    id: req.fence_id.clone(),
    start: req.start.clone(),
    end: req.end.clone(),
  };
  let begin = group
    .raft
    .client_write(KvWriteRequest::BeginRangeMigration {
      range: range.clone(),
    })
    .await
    .map_err(|err| format!("begin migration client_write failed: {err:?}"))?;
  if begin.data.value.as_deref() == Some(MIGRATION_REJECTED_RESPONSE) {
    return Err("another range migration is active".into());
  }
  let attempt = begin.log_id.index;
  let prepared: PrepareImportResponse = call_group_admin(
    registry,
    network,
    &req.target_group,
    "prepare_import",
    &PrepareImportRequest { range, attempt },
  )
  .await?;
  if prepared.sealed {
    return Ok(0);
  }

  let mut after = None;
  let mut total_copied = 0;
  let mut batch_seq = 0;
  loop {
    let (raw_entries, done) = group
      .kv_data
      .entries_in_range(
        req.start.clone(),
        req.end.clone(),
        after.clone(),
        DEFAULT_EXPORT_MAX_ENTRIES,
        DEFAULT_EXPORT_MAX_BYTES,
      )
      .await
      .map_err(|err| format!("precopy range failed: {err}"))?;
    after = raw_entries.last().map(|(key, _)| key.clone());
    total_copied += raw_entries.len();
    let entries = raw_entries
      .into_iter()
      .map(|(key, value)| MigrationEntry {
        key,
        value: Some(value),
      })
      .collect();
    let _: ImportBatchResponse = call_group_admin(
      registry,
      network,
      &req.target_group,
      "import_migration_batch",
      &MigrationBatchRequest {
        id: req.fence_id.clone(),
        attempt,
        batch_seq,
        entries,
      },
    )
    .await?;
    batch_seq += 1;
    if done {
      break;
    }
  }

  group
    .raft
    .client_write(KvWriteRequest::FenceRange {
      id: req.fence_id.clone(),
      start: req.start.clone(),
      end: req.end.clone(),
    })
    .await
    .map_err(|err| format!("commit range fence failed: {err:?}"))?;

  let mut after = None;
  loop {
    let (entries, done) = group
      .kv_data
      .migration_changes(
        req.fence_id.clone(),
        after.clone(),
        DEFAULT_EXPORT_MAX_ENTRIES,
        DEFAULT_EXPORT_MAX_BYTES,
      )
      .await
      .map_err(|err| format!("read migration changes failed: {err}"))?;
    after = entries.last().map(|entry| entry.key.clone());
    let _: ImportBatchResponse = call_group_admin(
      registry,
      network,
      &req.target_group,
      "import_migration_batch",
      &MigrationBatchRequest {
        id: req.fence_id.clone(),
        attempt,
        batch_seq,
        entries,
      },
    )
    .await?;
    batch_seq += 1;
    if done {
      break;
    }
  }
  let _: PingResponse = call_group_admin(
    registry,
    network,
    &req.target_group,
    "seal_import",
    &SealImportRequest {
      id: req.fence_id,
      attempt,
      batches: batch_seq,
    },
  )
  .await?;
  Ok(total_copied)
}

async fn execute_migrate_membership(
  network: &Libp2pNetworkFactory,
  group: GroupHandle,
  req: MigrateMembershipRequest,
) -> Result<MigrateMembershipResponse, String> {
  if req.target_replicas.is_empty() {
    return Err("target_replicas cannot be empty".to_string());
  }
  let Ok(_fence) = group.membership_fence.try_lock() else {
    return Err("another membership change is in progress for this group; retry later".to_string());
  };

  for (nid, bnode) in &req.target_replicas {
    if let Err(err) = network.register_node(nid.clone(), &bnode.addr).await {
      tracing::warn!(%nid, %err, "register target replica address failed during move");
    }
  }

  let metrics = group.raft.metrics().borrow_watched().clone();
  let view = MembershipView::from_metrics(&metrics);
  if !view.is_local_leader() {
    return Err("migrate_membership local node is not leader".to_string());
  }
  let members = view.members().clone();
  let voters = view.voters().clone();
  let target_voters: BTreeSet<NodeId> = req.target_replicas.keys().cloned().collect();

  for (nid, bnode) in &req.target_replicas {
    if !members.contains(nid) {
      group
        .raft
        .add_learner(nid.clone(), bnode.clone(), false)
        .await
        .map_err(|err| format!("add_learner {nid} failed: {err:?}"))?;
    }
  }

  for nid in &target_voters {
    if !voters.contains(nid)
      && let Err(err) = wait_for_join_member_rpc(
        group.raft.clone(),
        nid,
        0,
        Duration::from_millis(MEMBERSHIP_CATCH_UP_SLICE_MS),
      )
      .await
    {
      return Err(format!("learner catch-up pending for {nid}: {err}"));
    }
  }

  let current_metrics = group.raft.metrics().borrow_watched().clone();
  let current_view = MembershipView::from_metrics(&current_metrics);
  if !current_view.is_local_leader() {
    return Err("local node is no longer the leader".to_string());
  }
  let current_voters: BTreeSet<NodeId> = current_metrics
    .membership_config
    .membership()
    .voter_ids()
    .collect();
  if current_voters != target_voters {
    group
      .raft
      .change_membership(target_voters.clone(), false)
      .await
      .map_err(|err| format!("change_membership failed: {err:?}"))?;
  }

  Ok(MigrateMembershipResponse {
    ok: true,
    voters: target_voters.into_iter().collect(),
  })
}

pub(super) fn seq_after_migration(current: &ShardTopology, migration: &MigrationTask) -> u64 {
  let base = current.next_group_seq.max(1);
  if !matches!(migration.kind, MigrationKind::Split) {
    return base;
  }
  migration
    .target_group
    .rsplit_once("-s")
    .and_then(|(_, hex)| u64::from_str_radix(hex, 16).ok())
    .map_or(base, |seq_used| base.max(seq_used.saturating_add(1)))
}
