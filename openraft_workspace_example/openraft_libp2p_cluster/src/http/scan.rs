use std::sync::Arc;

use axum::{
  extract::State,
  http::StatusCode,
  response::{IntoResponse, Response},
};

use super::{AppState, Json};
use crate::{
  groups,
  sharding::{
    ShardTopology,
    admin::call_group_admin,
    pagination::{
      MAX_ATTEMPTS, MAX_RPC_CALLS, PAGE_RPC_COST, PageResponse, ScanRequest, ScanResponse,
      ScanSession,
    },
  },
};

async fn topology(state: &AppState, remaining: &mut usize) -> Result<ShardTopology, String> {
  if *remaining == 0 {
    return Err("scan retry: request RPC budget exhausted".into());
  }
  *remaining -= 1;
  let _permit = state.security.acquire_probe().await?;
  let topology: ShardTopology = call_group_admin(
    &state.registry,
    &state.network,
    groups::TASKS,
    "get_topology",
    &sonic_rs::json!({}),
  )
  .await?;
  state.registry.set_shard_topology(topology.clone());
  Ok(topology)
}

async fn attempt(
  state: &AppState,
  request: &ScanRequest,
  remaining: &mut usize,
) -> Result<ScanResponse, String> {
  let current = topology(state, remaining).await?;
  let mut session = ScanSession::new(request)?;
  let ranges = session.ranges(&current)?;
  let mut exhausted = false;
  for (id, group) in ranges {
    if session.is_full() {
      exhausted = true;
      break;
    }
    let Some(page_request) = session.request(&id, &group, current.version) else {
      continue;
    };
    if *remaining < PAGE_RPC_COST + 1 {
      exhausted = true;
      break;
    }
    *remaining -= PAGE_RPC_COST;
    let _permit = state.security.acquire_probe().await?;
    let page: Result<PageResponse, String> = call_group_admin(
      &state.registry,
      &state.network,
      &id,
      "list_prefix_page",
      &page_request,
    )
    .await;
    match page {
      Ok(page) => session.accept(&page_request, page)?,
      Err(error) if error == "scan entry exceeds page byte limit" && session.has_entries() => {
        exhausted = true;
        break;
      }
      Err(error) => return Err(error),
    }
  }
  if !exhausted && !session.is_full() {
    session.complete();
  }
  let confirmed = topology(state, remaining).await?;
  if confirmed.version != current.version {
    return Err("scan retry: topology changed before page completion".into());
  }
  session.finish(current.version)
}

pub async fn scan(
  State(state): State<Arc<AppState>>,
  Json(request): Json<ScanRequest>,
) -> Response {
  if let Err(error) = ScanSession::new(&request) {
    return (
      StatusCode::BAD_REQUEST,
      Json(sonic_rs::json!({"ok": false, "error": error})),
    )
      .into_response();
  }
  if state.registry.layout().is_none() {
    return (
      StatusCode::CONFLICT,
      Json(sonic_rs::json!({"ok": false, "error": "scan requires --shard-layout"})),
    )
      .into_response();
  }
  let mut remaining = MAX_RPC_CALLS;
  let mut last_error = "scan unavailable".to_owned();
  for _ in 0 .. MAX_ATTEMPTS {
    match attempt(&state, &request, &mut remaining).await {
      Ok(response) => return Json(response).into_response(),
      Err(error) if error.contains("exceeds") => {
        return (
          StatusCode::PAYLOAD_TOO_LARGE,
          Json(sonic_rs::json!({"ok": false, "error": error})),
        )
          .into_response();
      }
      Err(error) if error == "scan collection not found" => {
        return (
          StatusCode::NOT_FOUND,
          Json(sonic_rs::json!({"ok": false, "error": error})),
        )
          .into_response();
      }
      Err(error) => last_error = error,
    }
    if remaining < PAGE_RPC_COST + 2 {
      break;
    }
  }
  (
    StatusCode::SERVICE_UNAVAILABLE,
    Json(sonic_rs::json!({"ok": false, "error": last_error})),
  )
    .into_response()
}
