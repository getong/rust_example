use std::{
  collections::{BTreeSet, HashMap},
  sync::Arc,
  time::Duration,
};

use axum::{
  extract::{Path, Query, State},
  http::StatusCode,
  response::{IntoResponse, Response},
};
use futures::StreamExt;

use super::{AppState, Json};

pub async fn get_operation(
  State(state): State<Arc<AppState>>,
  axum::Extension(principal): axum::Extension<super::security::Principal>,
  Path(key): Path<String>,
) -> Response {
  if key.is_empty()
    || key.len() > 128
    || !key
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
  {
    return (StatusCode::BAD_REQUEST, "invalid idempotency key").into_response();
  }
  let _permit = match state.security.acquire_probe().await {
    Ok(permit) => permit,
    Err(error) => return (StatusCode::SERVICE_UNAVAILABLE, error).into_response(),
  };
  let topology = match fetch_fresh_topology(&state).await {
    Ok(topology) => topology,
    Err(error) => return (StatusCode::SERVICE_UNAVAILABLE, error).into_response(),
  };
  let operation_id = super::security::migration_operation_id(&principal.subject, &key);
  match topology.operation_status(&operation_id) {
    Some(status) => Json(status).into_response(),
    None => (StatusCode::NOT_FOUND, Json(sonic_rs::json!({
      "operation_id": operation_id, "status": "unknown", "topology_version": topology.version,
      "history_capacity": topology.operation_history_capacity(),
      "error": "operation not found in retained history; this does not prove it was never committed"
    }))).into_response(),
  }
}
use crate::{
  GroupId, NodeId, groups,
  sharding::{
    ShardTopology,
    admin::{
      RequestMergeRequest, RequestMergeResponse, RequestMoveRequest, RequestMoveResponse,
      RequestSplitRequest, RequestSplitResponse, call_group_admin,
    },
  },
};

#[derive(Debug, serde::Deserialize)]
pub struct SplitHttpRequest {
  #[serde(alias = "group")]
  pub group_id: GroupId,
  #[serde(default)]
  pub key: Option<String>,
  #[serde(default)]
  pub target_replicas: Option<Vec<NodeId>>,
  #[serde(default)]
  pub wait: Option<bool>,
  #[serde(default)]
  pub wait_timeout_ms: Option<u64>,
}

pub async fn update_policy(
  State(state): State<Arc<AppState>>,
  Json(request): Json<crate::sharding::admin::SchedulingPolicyRequest>,
) -> Response {
  if state.registry.layout().is_none() {
    return (
      StatusCode::CONFLICT,
      "node is not running in --shard-layout mode",
    )
      .into_response();
  }
  let result: Result<crate::sharding::admin::TopologyCasResponse, String> = call_group_admin(
    &state.registry,
    &state.network,
    groups::TASKS,
    "set_scheduling_policy",
    &request,
  )
  .await;
  match result {
    Ok(response) => {
      let status = if response.applied {
        StatusCode::OK
      } else {
        StatusCode::CONFLICT
      };
      tracing::info!(
        expected_version = request.expected_version,
        topology_version = response.version,
        applied = response.applied,
        "shard scheduling policy update completed"
      );
      (status, Json(response)).into_response()
    }
    Err(error) => (
      admin_failure_status(&error),
      Json(sonic_rs::json!({ "ok": false, "error": error })),
    )
      .into_response(),
  }
}

pub async fn get_capacity(State(state): State<Arc<AppState>>) -> Response {
  let topology = match fetch_fresh_topology(&state).await {
    Ok(topology) => topology,
    Err(error) => {
      return (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(sonic_rs::json!({
          "ok": false, "error": error,
        })),
      )
        .into_response();
    }
  };
  let results = futures::stream::iter(topology.groups.clone().into_iter().map(
    |(group_id, group)| {
      let state = state.clone();
      async move {
        let _permit = state.security.acquire_probe().await?;
        let stats: crate::sharding::admin::SplitPointResponse = call_group_admin(
          &state.registry,
          &state.network,
          &group_id,
          "split_point",
          &crate::sharding::admin::SplitPointRequest {
            start: group.start.clone(),
            end: group.end.clone(),
            by_bytes: true,
          },
        )
        .await?;
        Ok::<_, String>(crate::kubernetes::GroupCapacity {
          group_id: group_id.clone(),
          bytes: stats.bytes,
          replicas: group.replicas.len() as u64,
          splittable: stats.split_key.is_some() && group.collection != groups::TASKS,
        })
      }
    },
  ))
  .buffer_unordered(8)
  .collect::<Vec<_>>()
  .await;
  let groups = match results.into_iter().collect::<Result<Vec<_>, _>>() {
    Ok(groups) => groups,
    Err(error) => {
      return (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(sonic_rs::json!({
          "ok": false, "error": error,
        })),
      )
        .into_response();
    }
  };
  let current = match fetch_fresh_topology(&state).await {
    Ok(current) => current,
    Err(error) => {
      return (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(sonic_rs::json!({"ok": false, "error": error})),
      )
        .into_response();
    }
  };
  if current.version != topology.version {
    return (
      StatusCode::SERVICE_UNAVAILABLE,
      Json(sonic_rs::json!({
        "ok": false, "error": "topology changed during capacity scan; retry",
      })),
    )
      .into_response();
  }
  Json(crate::kubernetes::CapacitySnapshot {
    topology_version: topology.version,
    migrating: !topology.migrations.is_empty() || !topology.pending_cleanup.is_empty(),
    groups,
  })
  .into_response()
}

#[derive(Debug, serde::Deserialize)]
pub struct MoveHttpRequest {
  #[serde(alias = "group")]
  pub group_id: GroupId,
  pub target_nodes: Vec<NodeId>,
  #[serde(default)]
  pub wait: Option<bool>,
  #[serde(default)]
  pub wait_timeout_ms: Option<u64>,
}

#[derive(Debug, serde::Deserialize)]
pub struct MergeHttpRequest {
  #[serde(alias = "group_id")]
  pub source_group: GroupId,
  pub target_group: GroupId,
  #[serde(default)]
  pub wait: Option<bool>,
  #[serde(default)]
  pub wait_timeout_ms: Option<u64>,
}

pub async fn request_merge(
  State(state): State<Arc<AppState>>,
  axum::Extension(operation): axum::Extension<super::security::MigrationOperation>,
  Query(query): Query<HashMap<String, String>>,
  Json(body): Json<MergeHttpRequest>,
) -> Response {
  if state.registry.layout().is_none() {
    return (
      StatusCode::CONFLICT,
      Json(sonic_rs::json!({
        "ok": false, "error": "node is not running in --shard-layout mode"
      })),
    )
      .into_response();
  }
  let requested: RequestMergeResponse = match call_group_admin(
    &state.registry,
    &state.network,
    groups::TASKS,
    "request_merge",
    &RequestMergeRequest {
      source_group: body.source_group.clone(),
      target_group: body.target_group.clone(),
      operation_id: Some(operation.0),
    },
  )
  .await
  {
    Ok(response) => response,
    Err(err) => {
      return (
        admin_failure_status(&err),
        Json(sonic_rs::json!({ "ok": false, "error": err })),
      )
        .into_response();
    }
  };
  let should_wait = wants_wait(body.wait, &query);
  let mut completed = false;
  let mut final_topology = state
    .registry
    .shard_topology()
    .map(|topology| (*topology).clone());
  if should_wait {
    let deadline = tokio::time::Instant::now() + wait_timeout(body.wait_timeout_ms, &query);
    while tokio::time::Instant::now() < deadline {
      if let Ok(Ok(topology)) =
        tokio::time::timeout_at(deadline, fetch_fresh_topology(&state)).await
      {
        completed = topology.retired_groups.contains(&body.source_group)
          && topology.groups.contains_key(&body.target_group)
          && !topology
            .migrations
            .iter()
            .chain(&topology.pending_cleanup)
            .any(|task| task.id == requested.migration_id);
        final_topology = Some(topology);
        if completed {
          break;
        }
      }
      tokio::time::sleep(Duration::from_millis(150)).await;
    }
  }
  let status = if should_wait && !completed {
    StatusCode::ACCEPTED
  } else {
    StatusCode::OK
  };
  (
    status,
    Json(sonic_rs::json!({
      "ok": true, "completed": completed, "migration_id": requested.migration_id,
      "source_group": requested.source_group, "target_group": requested.target_group,
      "topology": final_topology,
    })),
  )
    .into_response()
}

fn admin_failure_status(message: &str) -> StatusCode {
  if message.contains("in progress")
    || message.contains("already match")
    || message.contains("version exhausted")
  {
    StatusCode::CONFLICT
  } else if crate::sharding::admin::is_transient_admin_error(message) {
    StatusCode::SERVICE_UNAVAILABLE
  } else {
    StatusCode::BAD_REQUEST
  }
}

async fn fetch_fresh_topology(state: &AppState) -> Result<ShardTopology, String> {
  call_group_admin::<ShardTopology>(
    &state.registry,
    &state.network,
    groups::TASKS,
    "get_topology",
    &sonic_rs::json!({}),
  )
  .await
}

fn wants_wait(body_wait: Option<bool>, query: &HashMap<String, String>) -> bool {
  body_wait.unwrap_or(false) || query.get("wait").is_some_and(|v| v == "true" || v == "1")
}

fn wait_timeout(body_timeout_ms: Option<u64>, query: &HashMap<String, String>) -> Duration {
  let ms = body_timeout_ms
    .or_else(|| {
      query
        .get("wait_timeout_ms")
        .and_then(|v| v.parse::<u64>().ok())
    })
    .unwrap_or(25_000)
    .min(90_000);
  Duration::from_millis(ms)
}

pub async fn get_topology(State(state): State<Arc<AppState>>) -> Response {
  if state.registry.layout().is_none() {
    return (
      StatusCode::CONFLICT,
      Json(sonic_rs::json!({
        "ok": false,
        "error": "node is not running in --shard-layout mode"
      })),
    )
      .into_response();
  }
  let topology = tokio::time::timeout(
    Duration::from_millis(2_500),
    crate::sharding::refresh_topology_from_remote(&state.registry, &state.network),
  )
  .await
  .ok()
  .flatten()
  .or_else(|| state.registry.shard_topology().map(|t| (*t).clone()));
  let local_groups: Vec<GroupId> = state
    .registry
    .all()
    .map(|groups| groups.keys().cloned().collect())
    .unwrap_or_default();
  Json(sonic_rs::json!({
    "ok": true,
    "node_id": state.node_id,
    "local_groups": local_groups,
    "topology": topology,
  }))
  .into_response()
}

pub async fn request_split(
  State(state): State<Arc<AppState>>,
  axum::Extension(operation): axum::Extension<super::security::MigrationOperation>,
  Query(query): Query<HashMap<String, String>>,
  Json(body): Json<SplitHttpRequest>,
) -> Response {
  if state.registry.layout().is_none() {
    return (
      StatusCode::CONFLICT,
      Json(sonic_rs::json!({ "ok": false, "error": "node is not running in --shard-layout mode" })),
    )
      .into_response();
  }
  let payload = RequestSplitRequest {
    group_id: body.group_id.clone(),
    key: body.key.clone(),
    target_replicas: body.target_replicas.clone(),
    operation_id: Some(operation.0),
  };
  tracing::info!(source_group = %payload.group_id, operation_id = ?payload.operation_id, "shard split requested");
  let requested: RequestSplitResponse = match call_group_admin(
    &state.registry,
    &state.network,
    groups::TASKS,
    "request_split",
    &payload,
  )
  .await
  {
    Ok(resp) => resp,
    Err(err) => {
      return (
        admin_failure_status(&err),
        Json(sonic_rs::json!({ "ok": false, "error": err })),
      )
        .into_response();
    }
  };

  let mut completed = false;
  let mut final_topology = state.registry.shard_topology().map(|t| (*t).clone());
  if wants_wait(body.wait, &query) {
    let deadline = tokio::time::Instant::now() + wait_timeout(body.wait_timeout_ms, &query);
    while tokio::time::Instant::now() < deadline {
      tokio::time::sleep(Duration::from_millis(150)).await;
      if let Ok(topology) = fetch_fresh_topology(&state).await {
        let still_pending = topology
          .migrations
          .iter()
          .chain(topology.pending_cleanup.iter())
          .any(|m| m.id == requested.migration_id);
        if !still_pending {
          completed = topology.groups.contains_key(&requested.target_group);
          final_topology = Some(topology);
          break;
        }
        final_topology = Some(topology);
      }
    }
  } else if let Ok(topology) = fetch_fresh_topology(&state).await {
    final_topology = Some(topology);
  }

  let status = if body.wait.unwrap_or(false) || wants_wait(body.wait, &query) {
    if completed {
      StatusCode::OK
    } else {
      StatusCode::ACCEPTED
    }
  } else {
    StatusCode::OK
  };
  (
    status,
    Json(sonic_rs::json!({
      "ok": true,
      "completed": completed,
      "migration_id": requested.migration_id,
      "source_group": requested.source_group,
      "target_group": requested.target_group,
      "mid_key": requested.mid_key,
      "topology": final_topology,
    })),
  )
    .into_response()
}

pub async fn request_move(
  State(state): State<Arc<AppState>>,
  axum::Extension(operation): axum::Extension<super::security::MigrationOperation>,
  Query(query): Query<HashMap<String, String>>,
  Json(body): Json<MoveHttpRequest>,
) -> Response {
  if state.registry.layout().is_none() {
    return (
      StatusCode::CONFLICT,
      Json(sonic_rs::json!({ "ok": false, "error": "node is not running in --shard-layout mode" })),
    )
      .into_response();
  }
  let target_set: BTreeSet<NodeId> = body.target_nodes.iter().cloned().collect();
  let payload = RequestMoveRequest {
    group_id: body.group_id.clone(),
    target_nodes: body.target_nodes.clone(),
    operation_id: Some(operation.0),
  };
  tracing::info!(source_group = %payload.group_id, operation_id = ?payload.operation_id, "shard move requested");
  let requested: RequestMoveResponse = match call_group_admin(
    &state.registry,
    &state.network,
    groups::TASKS,
    "request_move",
    &payload,
  )
  .await
  {
    Ok(resp) => resp,
    Err(err) => {
      return (
        admin_failure_status(&err),
        Json(sonic_rs::json!({ "ok": false, "error": err })),
      )
        .into_response();
    }
  };

  let should_wait = wants_wait(body.wait, &query);
  let mut completed = false;
  let mut final_topology = state.registry.shard_topology().map(|t| (*t).clone());
  if should_wait {
    let deadline = tokio::time::Instant::now() + wait_timeout(body.wait_timeout_ms, &query);
    while tokio::time::Instant::now() < deadline {
      tokio::time::sleep(Duration::from_millis(150)).await;
      if let Ok(topology) = fetch_fresh_topology(&state).await {
        let still_pending = topology
          .migrations
          .iter()
          .any(|m| m.id == requested.migration_id);
        let replicas_match = topology.groups.get(&body.group_id).is_some_and(|g| {
          g.replicas.keys().collect::<BTreeSet<_>>() == target_set.iter().collect()
        });
        if !still_pending && replicas_match {
          completed = true;
          final_topology = Some(topology);
          break;
        }
        final_topology = Some(topology);
      }
    }
  } else if let Ok(topology) = fetch_fresh_topology(&state).await {
    final_topology = Some(topology);
  }

  let status = if should_wait && !completed {
    StatusCode::ACCEPTED
  } else {
    StatusCode::OK
  };
  (
    status,
    Json(sonic_rs::json!({
      "ok": true,
      "completed": completed,
      "migration_id": requested.migration_id,
      "group_id": requested.group_id,
      "topology": final_topology,
    })),
  )
    .into_response()
}
