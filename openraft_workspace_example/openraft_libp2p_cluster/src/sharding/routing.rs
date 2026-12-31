use std::{
  collections::{BTreeMap, BTreeSet, VecDeque},
  future::Future,
  time::Duration,
};

use futures::{FutureExt, StreamExt, future::BoxFuture};
use openraft::async_runtime::WatchReceiver;

use crate::{
  GroupId, GroupRegistry, NodeId,
  network::{openraft_dispatcher::process_sharded_kv_request, transport::Libp2pNetworkFactory},
  proto::raft_kv::{
    KeyValue, ListPrefixResponse, RaftKvRequest, RaftKvResponse, ShardAdminRequest,
    raft_kv_request::Op as KvRequestOp, raft_kv_response::Op as KvResponseOp,
  },
  types_kv::MOVED_PREFIX,
};

const MAX_TARGET_ATTEMPTS: usize = 64;

pub(crate) fn request_timeout() -> Duration {
  Duration::from_millis(crate::runtime_config::current().kv_request_timeout_ms)
}

pub(crate) async fn with_request_timeout<T>(
  group_id: &str,
  timeout: Duration,
  request: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
  tokio::time::timeout(timeout, request).await.map_err(|_| {
    format!(
      "REQUEST_TIMEOUT: group {group_id} did not respond within {}ms",
      timeout.as_millis()
    )
  })?
}

pub fn is_moved_message(message: &str) -> bool {
  message.starts_with(MOVED_PREFIX)
}

pub(crate) async fn route_kv_request(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  target_node_id: Option<NodeId>,
  request: RaftKvRequest,
) -> Result<(NodeId, RaftKvResponse), String> {
  if matches!(request.op, Some(KvRequestOp::ShardAdmin(_))) {
    return route_kv_request_inner(registry, network, target_node_id, request).await;
  }
  let started = std::time::Instant::now();
  let observation = super::pressure::request_observation(registry, &request);
  let result = with_request_timeout(
    &request.group_id.clone(),
    request_timeout(),
    route_kv_request_inner(registry, network, target_node_id, request),
  )
  .await;
  metrics::histogram!("shard_route_duration_seconds").record(started.elapsed().as_secs_f64());
  match &result {
    Err(_) => metrics::counter!("shard_route_error_total", "kind" => "routing").increment(1),
    Ok((_, response)) if matches!(response.op, Some(KvResponseOp::Error(_))) => {
      metrics::counter!("shard_route_error_total", "kind" => "response").increment(1);
    }
    _ => {}
  }
  if result
    .as_ref()
    .is_ok_and(|(_, response)| !matches!(response.op, Some(KvResponseOp::Error(_))))
    && let Some(observation) = observation
  {
    super::pressure::record(observation);
  }
  result
}

async fn route_kv_request_inner(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  target_node_id: Option<NodeId>,
  request: RaftKvRequest,
) -> Result<(NodeId, RaftKvResponse), String> {
  if request.group_id.is_empty() {
    return Err("missing group_id".to_string());
  }
  if matches!(request.op, Some(KvRequestOp::ShardAdmin(_))) {
    return route_physical_with_retry(registry, Some(network), target_node_id, request).await;
  }

  let topology = registry.shard_topology();
  let group_id = request.group_id.clone();
  let in_static_layout = registry
    .layout()
    .is_some_and(|layout| layout.groups.contains_key(&group_id));
  let in_topology_groups = topology
    .as_ref()
    .is_some_and(|t| t.groups.contains_key(&group_id));
  let is_collection_route = topology.is_some()
    && (in_static_layout
      || (!in_topology_groups
        && topology
          .as_ref()
          .is_some_and(|t| super::routing_index::is_collection(t, &group_id))));

  if !is_collection_route {
    return route_physical_with_retry(registry, Some(network), target_node_id, request).await;
  }

  if let Some(KvRequestOp::ListPrefix(list_prefix)) = &request.op {
    return route_collection_list_prefix(registry, network, group_id, list_prefix.clone()).await;
  }

  let key = match &request.op {
    Some(KvRequestOp::Get(op)) => op.key.clone(),
    Some(KvRequestOp::Set(op)) => op.key.clone(),
    Some(KvRequestOp::Update(op)) => op.key.clone(),
    Some(KvRequestOp::Delete(op)) => op.key.clone(),
    _ => return Err("missing request op".to_string()),
  };

  let deadline = tokio::time::Instant::now() + request_timeout();
  let mut last_error = format!("no shard range available for collection {group_id}");
  let mut target_hint = target_node_id;
  while tokio::time::Instant::now() < deadline {
    let topology = registry.shard_topology();
    let physical_group = topology
      .as_ref()
      .and_then(|t| super::routing_index::group_for_key(t, &group_id, &key));
    let Some(physical_group) = physical_group else {
      refresh_topology_from_remote(registry, network).await;
      tokio::time::sleep(Duration::from_millis(25)).await;
      continue;
    };
    let mut sub = request.clone();
    sub.group_id = physical_group;
    match route_to_physical_group(registry, Some(network), target_hint.take(), sub).await {
      Ok((node_id, response)) => {
        if let Some(KvResponseOp::Error(error)) = &response.op
          && is_moved_message(&error.message)
        {
          last_error = error.message.clone();
          refresh_topology_from_remote(registry, network).await;
          tokio::time::sleep(Duration::from_millis(25)).await;
          continue;
        }
        return Ok((node_id, response));
      }
      Err(error) => {
        last_error = error;
        tokio::time::sleep(Duration::from_millis(50)).await;
      }
    }
  }
  Err(format!("collection {group_id} unavailable: {last_error}"))
}

async fn route_physical_with_retry(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  target_node_id: Option<NodeId>,
  request: RaftKvRequest,
) -> Result<(NodeId, RaftKvResponse), String> {
  let deadline = tokio::time::Instant::now() + request_timeout();
  let mut last_error = format!("shard {} unavailable", request.group_id);
  let mut target_hint = target_node_id;
  loop {
    match route_to_physical_group(registry, network, target_hint.take(), request.clone()).await {
      Ok((node_id, response)) => return Ok((node_id, response)),
      Err(error) => {
        if error.starts_with("GROUP_NOT_FOUND:") || error.contains("does not host shard") {
          return Err(error);
        }
        last_error = error;
      }
    }
    if tokio::time::Instant::now() >= deadline {
      return Err(last_error);
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
  }
}

async fn route_collection_list_prefix(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  collection: GroupId,
  list_prefix: crate::proto::raft_kv::ListPrefixRequest,
) -> Result<(NodeId, RaftKvResponse), String> {
  let deadline = tokio::time::Instant::now() + request_timeout();
  let mut last_error = format!("no shard range available for collection {collection}");
  while tokio::time::Instant::now() < deadline {
    refresh_topology_from_remote(registry, network).await;
    let topology = registry.shard_topology();
    let Some(topology) = topology else {
      last_error = "shard topology unavailable".to_string();
      tokio::time::sleep(Duration::from_millis(30)).await;
      continue;
    };
    let physical_groups = super::routing_index::groups_for_collection(&topology, &collection);
    if physical_groups.is_empty() {
      last_error = format!("no shard range available for collection {collection}");
      tokio::time::sleep(Duration::from_millis(30)).await;
      continue;
    }

    let mut futures = Vec::with_capacity(physical_groups.len());
    for physical_group in &physical_groups {
      let Some(spec) = topology.groups.get(physical_group) else {
        continue;
      };
      let slice_req = crate::sharding::admin::ListPrefixSliceRequest {
        group_id: physical_group.clone(),
        collection: collection.clone(),
        start: spec.start.clone(),
        end: spec.end.clone(),
        prefix: list_prefix.prefix.clone(),
      };
      let physical_group = physical_group.clone();
      futures.push(tokio::time::timeout(Duration::from_secs(6), async move {
        crate::sharding::admin::call_group_admin::<crate::sharding::admin::ListPrefixSliceResponse>(
          registry,
          network,
          &physical_group,
          "list_prefix_slice",
          &slice_req,
        )
        .await
      }));
    }
    let results = futures::stream::iter(futures)
      .buffer_unordered(8)
      .collect::<Vec<_>>()
      .await;
    let mut merged: BTreeMap<String, String> = BTreeMap::new();
    let mut retry = false;
    for result in results {
      match result {
        Ok(Ok(list)) => {
          for kv in list.entries {
            if !kv.key.starts_with('\0') {
              merged.insert(kv.key, kv.value);
            }
          }
        }
        Ok(Err(error)) => {
          last_error = error;
          retry = true;
        }
        Err(_) => {
          last_error = "list_prefix_slice timed out".to_string();
          retry = true;
        }
      }
    }
    let confirmed = refresh_topology_from_remote(registry, network).await;
    if confirmed
      .as_ref()
      .is_none_or(|current| current.version != topology.version)
    {
      last_error = "list_prefix_slice retry: topology version changed or unavailable".to_string();
      retry = true;
    }
    if !retry {
      let entries = merged
        .into_iter()
        .map(|(key, value)| KeyValue { key, value })
        .collect();
      return Ok((
        NodeId::from(network.local_peer_id()),
        RaftKvResponse {
          op: Some(KvResponseOp::ListPrefix(ListPrefixResponse { entries })),
        },
      ));
    }
    refresh_topology_from_remote(registry, network).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
  }
  Err(format!(
    "list_prefix unavailable for {collection}: {last_error}"
  ))
}

pub(crate) fn route_to_physical_group(
  registry: &GroupRegistry,
  network: Option<&Libp2pNetworkFactory>,
  target_node_id: Option<NodeId>,
  request: RaftKvRequest,
) -> BoxFuture<'static, Result<(NodeId, RaftKvResponse), String>> {
  let registry = registry.clone();
  let network = network.cloned();
  async move {
    let registry = &registry;
    let network = network.as_ref();
    let group_id = request.group_id.clone();
    let topology = registry.shard_topology();
    let members = match topology.as_ref() {
      Some(topology) => topology.physical_members(&group_id),
      None => registry
        .layout()
        .and_then(|layout| layout.groups.get(&group_id).cloned()),
    }
    .ok_or_else(|| format!("GROUP_NOT_FOUND: unknown group_id={group_id}"))?;
    if let Some(target) = &target_node_id
      && !members.contains_key(target)
    {
      return Err(format!(
        "target node {target} does not host shard {group_id}"
      ));
    }

    let local_leader = registry
      .get(&group_id)
      .and_then(|group| group.raft.metrics().borrow_watched().current_leader.clone());
    let mut targets: VecDeque<(NodeId, bool)> = target_node_id
      .into_iter()
      .map(|id| (id, false))
      .chain(local_leader.into_iter().map(|id| (id, true)))
      .chain(members.keys().cloned().map(|id| (id, false)))
      .collect();
    let mut attempted = BTreeSet::new();
    let local_node_id = network
      .map(|network| NodeId::from(network.local_peer_id()))
      .or_else(|| {
        registry
          .get(&group_id)
          .map(|group| group.raft.metrics().borrow_watched().id.clone())
      });
    let mut last_error = "no leader available".to_string();

    while let Some((target, from_hint)) = targets.pop_front() {
      if attempted.len() >= MAX_TARGET_ATTEMPTS || !attempted.insert(target.clone()) {
        continue;
      }
      if !from_hint && !members.contains_key(&target) {
        continue;
      }

      let attempt = async {
        if Some(&target) == local_node_id.as_ref() {
          let Some(group) = registry.get(&group_id) else {
            return Err(format!("shard {group_id} is not hosted locally"));
          };
          if let Some(KvRequestOp::ShardAdmin(admin)) = &request.op {
            Ok(
              Box::pin(crate::sharding::admin::handle_shard_admin(
                registry,
                network,
                &group_id,
                group,
                admin.clone(),
              ))
              .await,
            )
          } else {
            Ok(
              process_sharded_kv_request(registry, group.raft, group.kv_data, request.clone())
                .await,
            )
          }
        } else {
          let Some(network) = network else {
            return Err(format!(
              "no network transport to route shard {group_id} to {target}"
            ));
          };
          let mut sub = request.clone();
          sub.group_id = group_id.clone();
          sub.local_physical = true;
          network
            .request_kv(target.clone(), sub)
            .await
            .map_err(|error| error.to_string())
        }
      };
      let result = if matches!(request.op, Some(KvRequestOp::ShardAdmin(_))) {
        attempt.await
      } else {
        with_request_timeout(
          &group_id,
          request_timeout().min(Duration::from_secs(2)),
          attempt,
        )
        .await
      };
      let response = match result {
        Ok(response) => response,
        Err(error) => {
          last_error = error;
          continue;
        }
      };

      if let Some(KvResponseOp::Error(error)) = &response.op {
        if !error.leader_id.is_empty() {
          targets.push_front((NodeId::new(&error.leader_id), true));
          last_error = error.message.clone();
          continue;
        }
        if is_moved_message(&error.message) {
          return Ok((target, response));
        }
        if is_retryable_route_error(&error.message) {
          last_error = error.message.clone();
          continue;
        }
        return Ok((target, response));
      }
      return Ok((target, response));
    }
    Err(format!("shard {group_id} unavailable: {last_error}"))
  }
  .boxed()
}

fn is_retryable_route_error(message: &str) -> bool {
  message == "no leader available"
    || message.contains("not hosted locally")
    || message.contains("forward_to_leader")
    || message.contains("ForwardToLeader")
    || message.contains("not the leader")
    || message.contains("another membership change is in progress")
    || message.contains("shard topology range not found")
}

pub(crate) async fn refresh_topology_from_remote(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
) -> Option<crate::sharding::ShardTopology> {
  let started = std::time::Instant::now();
  let request = RaftKvRequest {
    group_id: crate::groups::TASKS.to_string(),
    local_physical: false,
    op: Some(KvRequestOp::ShardAdmin(ShardAdminRequest {
      method: "get_topology".to_string(),
      payload: "{}".to_string(),
    })),
  };
  let result = with_request_timeout(
    crate::groups::TASKS,
    Duration::from_secs(2),
    route_to_physical_group(registry, Some(network), None, request),
  )
  .await;
  metrics::histogram!("shard_topology_remote_refresh_duration_seconds")
    .record(started.elapsed().as_secs_f64());
  if let Ok((_, response)) = result
    && let Some(KvResponseOp::ShardAdmin(admin)) = response.op
    && let Ok(mut topology) = sonic_rs::from_str::<crate::sharding::ShardTopology>(&admin.payload)
  {
    if topology.version == 0
      && let Some(layout) = registry.layout()
    {
      topology = crate::sharding::ShardTopology::from_layout(layout);
    }
    registry.set_shard_topology(topology.clone());
    return Some(topology);
  }
  metrics::counter!("shard_topology_remote_refresh_error_total").increment(1);

  let local_tasks = registry.get(crate::groups::TASKS)?;
  let topology =
    crate::sharding::admin::read_topology_for_tasks_group(registry, &local_tasks.kv_data)
      .await
      .ok()?;
  registry.set_shard_topology(topology.clone());
  Some(topology)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test(start_paused = true)]
  async fn deadline_cancels_a_stalled_inflight_request() {
    let started = tokio::time::Instant::now();
    let result =
      with_request_timeout::<()>("users", Duration::from_millis(250), std::future::pending()).await;
    assert!(result.unwrap_err().starts_with("REQUEST_TIMEOUT:"));
    assert_eq!(started.elapsed(), Duration::from_millis(250));
  }
}
