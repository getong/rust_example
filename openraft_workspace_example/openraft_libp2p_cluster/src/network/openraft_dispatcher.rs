use std::{collections::BTreeSet, time::Duration};

use async_trait::async_trait;
use openraft::{BasicNode, async_runtime::WatchReceiver, log_id::RaftLogId};

use crate::{
  NodeId,
  network::{
    coordination::MembershipView,
    dispatcher::SwarmRequestDispatcher,
    rpc::{
      AddLearnerRequest, AddLearnerRpcResponse, JoinClusterRequest, JoinClusterResponse, RaftRpcOp,
      RaftRpcRequest, RaftRpcResponse,
    },
  },
  proto::raft_kv::{
    ErrorResponse, RaftKvRequest, RaftKvResponse, raft_kv_request::Op as KvRequestOp,
    raft_kv_response::Op as KvResponseOp,
  },
  rocksstore_crud::{RocksRequest, TypeConfig},
  store::{KvData, ensure_linearizable_read},
  typ::{AppendReply, Raft, Snapshot},
  types_kv::Request as KvWriteRequest,
};

#[derive(Clone)]
pub struct OpenRaftDispatcher {
  /// Injected group registry: production wiring passes the composition-root
  /// instance, tests can pass an isolated instance.
  registry: crate::GroupRegistry,
  network: Option<crate::network::transport::Libp2pNetworkFactory>,
}

impl OpenRaftDispatcher {
  pub fn with_registry(registry: crate::GroupRegistry) -> Self {
    Self {
      registry,
      network: None,
    }
  }

  pub fn with_network(mut self, network: crate::network::transport::Libp2pNetworkFactory) -> Self {
    self.network = Some(network);
    self
  }
}

#[async_trait]
impl SwarmRequestDispatcher for OpenRaftDispatcher {
  async fn handle_raft(&self, request: RaftRpcRequest) -> RaftRpcResponse {
    if self.registry.layout().is_some()
      && matches!(
        request.op,
        RaftRpcOp::JoinCluster(_) | RaftRpcOp::AddLearner(_)
      )
    {
      return RaftRpcResponse::Error(
        "shard membership is fixed by --shard-layout; data migration is required to change \
         placement"
          .into(),
      );
    }
    let group_id = request.group_id.clone();
    let Some(group) = self.registry.get(&group_id) else {
      return RaftRpcResponse::Error(format!("unknown group_id={group_id}"));
    };

    let op_name = raft_op_name(&request.op);
    // An inbound vote request means an election is underway somewhere in
    // this group — count them to make election churn observable.
    if matches!(request.op, RaftRpcOp::Vote(_)) {
      metrics::counter!("raft_election_count_total", "group" => group_id.clone()).increment(1);
    }
    let started = std::time::Instant::now();
    let response = handle_inbound_rpc(group, request.op).await;
    metrics::histogram!(
      "raft_rpc_duration_seconds",
      "group" => group_id,
      "op" => op_name,
    )
    .record(started.elapsed().as_secs_f64());
    response
  }

  async fn handle_kv(&self, request: RaftKvRequest) -> RaftKvResponse {
    if let Some(KvRequestOp::ShardAdmin(admin)) = &request.op
      && admin.method == "node_pressure"
    {
      return match crate::sharding::node_pressure_payload(&self.registry).await {
        Ok(payload) => RaftKvResponse {
          op: Some(KvResponseOp::ShardAdmin(
            crate::proto::raft_kv::ShardAdminResponse { payload },
          )),
        },
        Err(error) => kv_error_response(error),
      };
    }
    let group_id = request.group_id.clone();
    if group_id.is_empty() {
      return kv_error_response("missing group_id");
    }

    if self.registry.layout().is_some()
      && !request.local_physical
      && !matches!(request.op, Some(KvRequestOp::ShardAdmin(_)))
      && let Some(network) = &self.network
    {
      return match crate::sharding::route_kv_request(&self.registry, network, None, request).await {
        Ok((_, response)) => response,
        Err(error) => kv_error_response(error),
      };
    }

    let Some(group) = self.registry.get(&group_id) else {
      if !request.local_physical
        && self.registry.layout().is_some()
        && let Some(network) = &self.network
      {
        return match crate::sharding::route_kv_request(&self.registry, network, None, request).await
        {
          Ok((_, response)) => response,
          Err(error) => kv_error_response(error),
        };
      }
      if request.local_physical {
        return kv_error_response(format!("shard {group_id} not hosted locally on this node"));
      }
      return kv_error_response(format!("unknown group_id={group_id}"));
    };

    if let Some(KvRequestOp::ShardAdmin(admin)) = &request.op {
      return crate::sharding::admin::handle_shard_admin(
        &self.registry,
        self.network.as_ref(),
        &group_id,
        group,
        admin.clone(),
      )
      .await;
    }

    let process = async {
      if self.registry.layout().is_some() {
        Ok(process_sharded_kv_request(&self.registry, group.raft, group.kv_data, request).await)
      } else {
        Ok(process_kv_request(group.raft, group.kv_data, request).await)
      }
    };
    match crate::sharding::routing::with_request_timeout(
      &group_id,
      crate::sharding::routing::request_timeout(),
      process,
    )
    .await
    {
      Ok(response) => response,
      Err(error) => kv_error_response(error),
    }
  }

  async fn handle_sqlite_sync(
    &self,
    request: crate::sqlite_sync_rpc::SqliteSyncRpcRequestMessage,
  ) -> crate::sqlite_sync_rpc::SqliteSyncRpcResponseMessage {
    crate::sqlite_cache::process_sqlite_sync_rpc_request(request, self.registry.clone()).await
  }

  async fn handle_task_rpc(
    &self,
    request: crate::tasks::rpc::TaskRpcRequestMessage,
  ) -> crate::tasks::rpc::TaskRpcResponseMessage {
    crate::tasks::rpc::process_task_rpc_request(request, self.registry.clone()).await
  }

  async fn handle_wasm_sync(
    &self,
    request: crate::wasm_sync::WasmSyncRequest,
  ) -> crate::wasm_sync::WasmSyncResponse {
    crate::wasm_sync::process_wasm_sync_request(request).await
  }
}

pub async fn process_kv_request(
  raft: Raft,
  kv_data: KvData,
  request: RaftKvRequest,
) -> RaftKvResponse {
  if request.group_id.is_empty() {
    return kv_error_response("missing group_id");
  }

  let metrics = raft.metrics().borrow_watched().clone();
  let membership = MembershipView::from_metrics(&metrics);
  if !membership.is_local_leader() {
    let Some(leader_id) = membership.current_leader().cloned() else {
      return kv_error_response("no leader available");
    };
    return kv_error_response_with_leader("forward_to_leader", leader_id.to_string());
  }

  let Some(op) = request.op else {
    return kv_error_response("missing request op");
  };

  match op {
    KvRequestOp::Get(req) => {
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      match kv_data.get(&req.key).await {
        Ok(Some(value)) => RaftKvResponse {
          op: Some(KvResponseOp::Get(crate::proto::raft_kv::GetValueResponse {
            found: true,
            value,
          })),
        },
        Ok(None) => RaftKvResponse {
          op: Some(KvResponseOp::Get(crate::proto::raft_kv::GetValueResponse {
            found: false,
            value: String::new(),
          })),
        },
        Err(err) => kv_error_response(format!("read rocksdb kv failed: {err}")),
      }
    }
    KvRequestOp::Set(req) => {
      let value = req.value;
      match raft
        .client_write(KvWriteRequest::Set {
          key: req.key,
          value: value.clone(),
        })
        .await
      {
        Ok(resp) => {
          let value = resp.data.value.unwrap_or(value);
          RaftKvResponse {
            op: Some(KvResponseOp::Set(crate::proto::raft_kv::SetValueResponse {
              ok: true,
              value,
            })),
          }
        }
        Err(err) => kv_error_response(format!("{err:?}")),
      }
    }
    KvRequestOp::Update(req) => {
      let key = req.key;
      let value = req.value;
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      let exists = match kv_data.contains_key(&key).await {
        Ok(exists) => exists,
        Err(err) => return kv_error_response(format!("read rocksdb kv failed: {err}")),
      };
      if !exists {
        RaftKvResponse {
          op: Some(KvResponseOp::Update(
            crate::proto::raft_kv::UpdateValueResponse {
              ok: false,
              value: String::new(),
            },
          )),
        }
      } else {
        match raft
          .client_write(KvWriteRequest::Set {
            key,
            value: value.clone(),
          })
          .await
        {
          Ok(resp) => {
            let value = resp.data.value.unwrap_or(value);
            RaftKvResponse {
              op: Some(KvResponseOp::Update(
                crate::proto::raft_kv::UpdateValueResponse { ok: true, value },
              )),
            }
          }
          Err(err) => kv_error_response(format!("{err:?}")),
        }
      }
    }
    KvRequestOp::Delete(req) => {
      let key = req.key;
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      let exists = match kv_data.contains_key(&key).await {
        Ok(exists) => exists,
        Err(err) => return kv_error_response(format!("read rocksdb kv failed: {err}")),
      };
      if !exists {
        RaftKvResponse {
          op: Some(KvResponseOp::Delete(
            crate::proto::raft_kv::DeleteValueResponse { ok: false },
          )),
        }
      } else {
        match raft.client_write(KvWriteRequest::Delete { key }).await {
          Ok(_) => RaftKvResponse {
            op: Some(KvResponseOp::Delete(
              crate::proto::raft_kv::DeleteValueResponse { ok: true },
            )),
          },
          Err(err) => kv_error_response(format!("{err:?}")),
        }
      }
    }
    KvRequestOp::ListPrefix(req) => {
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }

      let entries = match kv_data.entries_with_prefix(req.prefix).await {
        Ok(entries) => entries,
        Err(err) => return kv_error_response(format!("read rocksdb kv failed: {err}")),
      };
      let entries = entries
        .into_iter()
        .map(|(key, value)| crate::proto::raft_kv::KeyValue { key, value })
        .collect();
      RaftKvResponse {
        op: Some(KvResponseOp::ListPrefix(
          crate::proto::raft_kv::ListPrefixResponse { entries },
        )),
      }
    }
    KvRequestOp::ShardAdmin(_) => {
      kv_error_response("shard admin requests require --shard-layout mode")
    }
  }
}

pub(crate) async fn process_sharded_kv_request(
  registry: &crate::GroupRegistry,
  raft: Raft,
  kv_data: KvData,
  request: RaftKvRequest,
) -> RaftKvResponse {
  use crate::types_kv::{
    INTERNAL_KEY_PREFIX, MOVED_PREFIX, RANGE_FENCE_STATE_KEY, RANGE_FENCED_RESPONSE,
    bounds_overlap, key_in_bounds,
  };

  if request.group_id.is_empty() {
    return kv_error_response("missing group_id");
  }
  let group_id = request.group_id.clone();

  if matches!(request.op, Some(KvRequestOp::ShardAdmin(_))) {
    return kv_error_response("shard admin requests must go through shard admin dispatch");
  }

  let metrics = raft.metrics().borrow_watched().clone();
  let membership = MembershipView::from_metrics(&metrics);
  if !membership.is_local_leader() {
    let Some(leader_id) = membership.current_leader().cloned() else {
      return kv_error_response("no leader available");
    };
    return kv_error_response_with_leader("forward_to_leader", leader_id.to_string());
  }

  let Some(op) = request.op else {
    return kv_error_response("missing request op");
  };

  let moved_error = |reason: &str| -> RaftKvResponse {
    kv_error_response(format!("{MOVED_PREFIX}{reason} (group {group_id})"))
  };

  let Some(owned_bounds) = registry.shard_topology().and_then(|topology| {
    topology
      .groups
      .get(&group_id)
      .map(|g| (g.start.clone(), g.end.clone()))
  }) else {
    return moved_error("shard topology range not found");
  };

  let local_fences = || {
    let kv_data = kv_data.clone();
    async move {
      kv_data
        .read_applied_value(RANGE_FENCE_STATE_KEY)
        .await
        .ok()
        .flatten()
        .and_then(|raw| sonic_rs::from_str::<Vec<crate::types_kv::RangeFence>>(&raw).ok())
        .unwrap_or_default()
    }
  };

  let check_point_key =
    |key: &str, fences: &[crate::types_kv::RangeFence]| -> Option<RaftKvResponse> {
      if key.starts_with(INTERNAL_KEY_PREFIX) {
        return Some(kv_error_response(
          "keys starting with '\\0' are reserved for internal shard state",
        ));
      }
      if fences.iter().any(|fence| fence.contains(key)) {
        return Some(moved_error("key covered by local range fence"));
      }
      if !key_in_bounds(key, &owned_bounds.0, &owned_bounds.1) {
        return Some(moved_error("key outside owned range"));
      }
      None
    };

  match op {
    KvRequestOp::Get(req) => {
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      let fences = local_fences().await;
      if let Some(resp) = check_point_key(&req.key, &fences) {
        return resp;
      }
      match kv_data.get(&req.key).await {
        Ok(Some(value)) => RaftKvResponse {
          op: Some(KvResponseOp::Get(crate::proto::raft_kv::GetValueResponse {
            found: true,
            value,
          })),
        },
        Ok(None) => RaftKvResponse {
          op: Some(KvResponseOp::Get(crate::proto::raft_kv::GetValueResponse {
            found: false,
            value: String::new(),
          })),
        },
        Err(err) => kv_error_response(format!("read rocksdb kv failed: {err}")),
      }
    }
    KvRequestOp::Set(req) => {
      if req.key.starts_with(INTERNAL_KEY_PREFIX) {
        return kv_error_response("keys starting with '\\0' are reserved for internal shard state");
      }
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      let fences = local_fences().await;
      if let Some(resp) = check_point_key(&req.key, &fences) {
        return resp;
      }
      let value = req.value;
      match raft
        .client_write(KvWriteRequest::Set {
          key: req.key,
          value: value.clone(),
        })
        .await
      {
        Ok(resp) => {
          if resp.data.value.as_deref() == Some(RANGE_FENCED_RESPONSE) {
            return moved_error("write rejected by range fence");
          }
          let value = resp.data.value.unwrap_or(value);
          RaftKvResponse {
            op: Some(KvResponseOp::Set(crate::proto::raft_kv::SetValueResponse {
              ok: true,
              value,
            })),
          }
        }
        Err(err) => kv_error_response(format!("{err:?}")),
      }
    }
    KvRequestOp::Update(req) => {
      let key = req.key;
      let value = req.value;
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      let fences = local_fences().await;
      if let Some(resp) = check_point_key(&key, &fences) {
        return resp;
      }
      let exists = match kv_data.contains_key(&key).await {
        Ok(exists) => exists,
        Err(err) => return kv_error_response(format!("read rocksdb kv failed: {err}")),
      };
      if !exists {
        RaftKvResponse {
          op: Some(KvResponseOp::Update(
            crate::proto::raft_kv::UpdateValueResponse {
              ok: false,
              value: String::new(),
            },
          )),
        }
      } else {
        match raft
          .client_write(KvWriteRequest::Set {
            key,
            value: value.clone(),
          })
          .await
        {
          Ok(resp) => {
            if resp.data.value.as_deref() == Some(RANGE_FENCED_RESPONSE) {
              return moved_error("write rejected by range fence");
            }
            let value = resp.data.value.unwrap_or(value);
            RaftKvResponse {
              op: Some(KvResponseOp::Update(
                crate::proto::raft_kv::UpdateValueResponse { ok: true, value },
              )),
            }
          }
          Err(err) => kv_error_response(format!("{err:?}")),
        }
      }
    }
    KvRequestOp::Delete(req) => {
      let key = req.key;
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      let fences = local_fences().await;
      if let Some(resp) = check_point_key(&key, &fences) {
        return resp;
      }
      let exists = match kv_data.contains_key(&key).await {
        Ok(exists) => exists,
        Err(err) => return kv_error_response(format!("read rocksdb kv failed: {err}")),
      };
      if !exists {
        RaftKvResponse {
          op: Some(KvResponseOp::Delete(
            crate::proto::raft_kv::DeleteValueResponse { ok: false },
          )),
        }
      } else {
        match raft.client_write(KvWriteRequest::Delete { key }).await {
          Ok(resp) => {
            if resp.data.value.as_deref() == Some(RANGE_FENCED_RESPONSE) {
              return moved_error("write rejected by range fence");
            }
            RaftKvResponse {
              op: Some(KvResponseOp::Delete(
                crate::proto::raft_kv::DeleteValueResponse { ok: true },
              )),
            }
          }
          Err(err) => kv_error_response(format!("{err:?}")),
        }
      }
    }
    KvRequestOp::ListPrefix(req) => {
      if req.prefix.starts_with(INTERNAL_KEY_PREFIX) {
        return kv_error_response(
          "prefix starting with '\\0' is reserved for internal shard state",
        );
      }
      if let Err(err) = ensure_linearizable_read(&raft).await {
        return kv_error_response(format!("{err:?}"));
      }
      let fences = local_fences().await;
      if fences
        .iter()
        .any(|fence| bounds_overlap(&fence.start, &fence.end, &owned_bounds.0, &owned_bounds.1))
      {
        return moved_error("local range fence overlaps owned range");
      }
      let entries = match kv_data.entries_with_prefix(req.prefix).await {
        Ok(entries) => entries,
        Err(err) => return kv_error_response(format!("read rocksdb kv failed: {err}")),
      };
      let entries = entries
        .into_iter()
        .filter(|(key, _)| {
          !key.starts_with(INTERNAL_KEY_PREFIX)
            && key_in_bounds(key, &owned_bounds.0, &owned_bounds.1)
        })
        .map(|(key, value)| crate::proto::raft_kv::KeyValue { key, value })
        .collect();
      RaftKvResponse {
        op: Some(KvResponseOp::ListPrefix(
          crate::proto::raft_kv::ListPrefixResponse { entries },
        )),
      }
    }
    KvRequestOp::ShardAdmin(_) => {
      kv_error_response("unexpected shard admin op in sharded kv handler")
    }
  }
}

fn kv_error_response(message: impl Into<String>) -> RaftKvResponse {
  RaftKvResponse {
    op: Some(KvResponseOp::Error(ErrorResponse {
      message: message.into(),
      leader_id: String::new(),
    })),
  }
}

fn kv_error_response_with_leader(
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

/// Stable low-cardinality label for the raft RPC latency histogram.
fn raft_op_name(op: &RaftRpcOp) -> &'static str {
  match op {
    RaftRpcOp::AppendEntries(_) => "append_entries",
    RaftRpcOp::Vote(_) => "vote",
    RaftRpcOp::PreVote(_) => "pre_vote",
    RaftRpcOp::ClientWrite(_) => "client_write",
    RaftRpcOp::GetMetrics => "get_metrics",
    RaftRpcOp::JoinCluster(_) => "join_cluster",
    RaftRpcOp::AddLearner(_) => "add_learner",
    RaftRpcOp::FullSnapshot { .. } => "full_snapshot",
  }
}

async fn handle_inbound_rpc(group: crate::GroupHandle, request: RaftRpcOp) -> RaftRpcResponse {
  let raft = group.raft.clone();
  match request {
    RaftRpcOp::AppendEntries(req) => {
      let res = raft.append_entries(req).await;
      RaftRpcResponse::AppendEntries(res.map(AppendReply::from))
    }
    RaftRpcOp::Vote(req) => {
      let res = raft.vote(req).await;
      RaftRpcResponse::Vote(res)
    }
    RaftRpcOp::PreVote(req) => RaftRpcResponse::Vote(raft.pre_vote(req).await),
    RaftRpcOp::ClientWrite(req) => {
      let request = match req {
        RocksRequest::Set { key, value } | RocksRequest::Update { key, value } => {
          KvWriteRequest::Set { key, value }
        }
        RocksRequest::Delete { key } => KvWriteRequest::Delete { key },
      };
      let res = raft.client_write(request).await;
      RaftRpcResponse::ClientWrite(res)
    }
    RaftRpcOp::GetMetrics => {
      let metrics = raft.metrics().borrow_watched().clone();
      RaftRpcResponse::GetMetrics(metrics)
    }
    RaftRpcOp::JoinCluster(req) => {
      // Membership-mutating op: hold the group fence across the whole
      // add_learner → catch-up → change_membership window (see
      // GroupHandle::membership_fence). Busy fence → reject; joiners retry.
      let Ok(_fence) = group.membership_fence.try_lock() else {
        return RaftRpcResponse::Error(
          "another membership change is in progress for this group; retry later".to_string(),
        );
      };
      let res = handle_join_cluster(raft, req).await;
      RaftRpcResponse::JoinCluster(res)
    }
    RaftRpcOp::AddLearner(req) => {
      let Ok(_fence) = group.membership_fence.try_lock() else {
        return RaftRpcResponse::Error(
          "another membership change is in progress for this group; retry later".to_string(),
        );
      };
      let res = handle_add_learner(raft, req).await;
      RaftRpcResponse::AddLearner(res)
    }
    RaftRpcOp::FullSnapshot { vote, meta, data } => {
      let snapshot = Snapshot {
        meta,
        snapshot: std::io::Cursor::new(data),
      };

      let res = raft
        .install_full_snapshot(vote, snapshot)
        .await
        .map_err(|e| {
          openraft::error::RaftError::<TypeConfig, openraft::error::Infallible>::Fatal(e)
        });

      RaftRpcResponse::FullSnapshot(res)
    }
  }
}

async fn handle_add_learner(raft: Raft, req: AddLearnerRequest) -> AddLearnerRpcResponse {
  let (is_leader, leader_id, leader_addr) = {
    let metrics_rx = raft.metrics();
    let metrics = metrics_rx.borrow_watched();
    let view = MembershipView::from_metrics(&metrics);
    (
      view.is_local_leader(),
      view.current_leader().cloned(),
      view.leader_addr().map(str::to_owned),
    )
  };

  if !is_leader {
    return AddLearnerRpcResponse {
      ok: false,
      leader_id,
      leader_addr,
      error: Some("add_learner must be submitted to the leader node".to_string()),
    };
  }

  let node = BasicNode { addr: req.addr };
  match raft.add_learner(req.node_id.clone(), node, false).await {
    Ok(_) => AddLearnerRpcResponse {
      ok: true,
      leader_id,
      leader_addr,
      error: None,
    },
    Err(err) => AddLearnerRpcResponse {
      ok: false,
      leader_id,
      leader_addr,
      error: Some(format!("add_learner failed: {err:?}")),
    },
  }
}

async fn handle_join_cluster(raft: Raft, req: JoinClusterRequest) -> JoinClusterResponse {
  let metrics = raft.metrics().borrow_watched().clone();
  let view = MembershipView::from_metrics(&metrics);
  let before_voters = view.voters().clone();
  let leader_addr = view.leader_addr().map(str::to_owned);

  if !view.is_local_leader() {
    return JoinClusterResponse {
      ok: false,
      joined: false,
      already_member: false,
      voter_count: before_voters.len(),
      max_voters: req.max_voters,
      leader_id: metrics.current_leader,
      leader_addr,
      error: Some("membership changes must be submitted to the leader node".to_string()),
    };
  }

  if before_voters.contains(&req.node_id) {
    return JoinClusterResponse {
      ok: true,
      joined: false,
      already_member: true,
      voter_count: before_voters.len(),
      max_voters: req.max_voters,
      leader_id: metrics.current_leader,
      leader_addr,
      error: None,
    };
  }

  if before_voters.len() >= req.max_voters {
    return JoinClusterResponse {
      ok: true,
      joined: false,
      already_member: false,
      voter_count: before_voters.len(),
      max_voters: req.max_voters,
      leader_id: metrics.current_leader,
      leader_addr,
      error: Some("openraft control membership is full".to_string()),
    };
  }

  let node = BasicNode { addr: req.addr };
  let learner_log_index = match raft.add_learner(req.node_id.clone(), node, false).await {
    Ok(response) => response.log_id.index(),
    Err(err) => {
      return JoinClusterResponse {
        ok: false,
        joined: false,
        already_member: false,
        voter_count: before_voters.len(),
        max_voters: req.max_voters,
        leader_id: metrics.current_leader,
        leader_addr,
        error: Some(format!("add_learner failed: {err:?}")),
      };
    }
  };

  if let Err(err) = wait_for_join_member_rpc(
    raft.clone(),
    &req.node_id,
    learner_log_index,
    Duration::from_millis(req.catch_up_timeout_ms),
  )
  .await
  {
    let metrics = raft.metrics().borrow_watched().clone();
    let voter_count = MembershipView::from_metrics(&metrics).voter_count();
    return JoinClusterResponse {
      ok: false,
      joined: false,
      already_member: false,
      voter_count,
      max_voters: req.max_voters,
      leader_id: metrics.current_leader,
      leader_addr,
      error: Some(err),
    };
  }

  let voters = raft
    .metrics()
    .borrow_watched()
    .membership_config
    .membership()
    .voter_ids()
    .chain(std::iter::once(req.node_id.clone()))
    .collect::<BTreeSet<_>>();

  match raft.change_membership(voters.clone(), false).await {
    Ok(response) => {
      tracing::info!(
        node_id = %req.node_id,
        response = crate::network::logging::redacted(&response),
        "joined openraft control membership"
      );
      JoinClusterResponse {
        ok: true,
        joined: true,
        already_member: false,
        voter_count: voters.len(),
        max_voters: req.max_voters,
        leader_id: metrics.current_leader,
        leader_addr,
        error: None,
      }
    }
    Err(err) => JoinClusterResponse {
      ok: false,
      joined: false,
      already_member: false,
      voter_count: voters.len(),
      max_voters: req.max_voters,
      leader_id: metrics.current_leader,
      leader_addr,
      error: Some(format!("change_membership failed: {err:?}")),
    },
  }
}

pub(crate) async fn wait_for_join_member_rpc(
  raft: Raft,
  target_node_id: &NodeId,
  min_matched_index: u64,
  timeout: Duration,
) -> Result<(), String> {
  let deadline = tokio::time::Instant::now() + timeout;
  loop {
    let metrics = raft.metrics().borrow_watched().clone();
    if !MembershipView::from_metrics(&metrics).is_local_leader() {
      return Err("local node is no longer the leader".to_string());
    }

    let leader_last_log_index = metrics.last_log_index.unwrap_or(0);
    let target_index = metrics
      .replication
      .as_ref()
      .and_then(|replication| replication.get(target_node_id))
      .and_then(|matched| matched.as_ref())
      .map(RaftLogId::index)
      .unwrap_or(0);

    let required_index = leader_last_log_index.max(min_matched_index);
    if target_index >= required_index {
      return Ok(());
    }

    if tokio::time::Instant::now() >= deadline {
      return Err(format!(
        "learner did not catch up before timeout: matched_index={target_index}, \
         required_index={required_index}"
      ));
    }

    tokio::time::sleep(Duration::from_millis(500)).await;
  }
}
