use std::sync::Arc;

use axum::{
  extract::{Path, State},
  http::StatusCode,
  response::{IntoResponse, Response},
};
use openraft::async_runtime::WatchReceiver;

use super::{AppState, Json};
use crate::{GroupHandle, metadata, store::ensure_linearizable_read};

async fn leader_group(state: &AppState) -> Result<GroupHandle, Response> {
  let group = state
    .registry
    .get(metadata::GROUP_ID)
    .ok_or_else(|| (StatusCode::BAD_REQUEST, "this node does not host metadata").into_response())?;
  ensure_linearizable_read(&group.raft)
    .await
    .map_err(|error| {
      (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({
          "error": error.to_string(),
          "leader_id": group.raft.metrics().borrow_watched().current_leader,
        })),
      )
        .into_response()
    })?;
  Ok(group)
}

fn failure(error: impl std::fmt::Display) -> Response {
  (StatusCode::SERVICE_UNAVAILABLE, error.to_string()).into_response()
}

pub async fn list(State(state): State<Arc<AppState>>) -> Response {
  let group = match leader_group(&state).await {
    Ok(group) => group,
    Err(response) => return response,
  };
  match group
    .kv_data
    .entries_with_prefix(metadata::KEY_PREFIX.into())
    .await
  {
    Ok(entries) => {
      let records: Result<Vec<metadata::MetadataRecord>, _> = entries
        .into_iter()
        .map(|(_, value)| sonic_rs::from_str(&value))
        .collect();
      match records {
        Ok(records) => Json(records).into_response(),
        Err(error) => failure(error),
      }
    }
    Err(error) => failure(error),
  }
}

pub async fn get(State(state): State<Arc<AppState>>, Path(cluster_id): Path<String>) -> Response {
  let group = match leader_group(&state).await {
    Ok(group) => group,
    Err(response) => return response,
  };
  match group.kv_data.get(&metadata::record_key(&cluster_id)).await {
    Ok(Some(value)) => match sonic_rs::from_str::<metadata::MetadataRecord>(&value) {
      Ok(record) => Json(record).into_response(),
      Err(error) => failure(error),
    },
    Ok(None) => (StatusCode::NOT_FOUND, "unknown metadata cluster").into_response(),
    Err(error) => failure(error),
  }
}

pub async fn update(
  State(state): State<Arc<AppState>>,
  Path(cluster_id): Path<String>,
  Json(update): Json<metadata::MetadataUpdate>,
) -> Response {
  if let Err(error) = update.validate(&cluster_id) {
    return (StatusCode::BAD_REQUEST, error.to_string()).into_response();
  }
  let group = match leader_group(&state).await {
    Ok(group) => group,
    Err(response) => return response,
  };
  match group
    .raft
    .client_write(crate::types_kv::Request::MetadataUpdate { cluster_id, update })
    .await
  {
    Ok(response) => match response.data.value {
      Some(value) => match sonic_rs::from_str::<metadata::MetadataRecord>(&value) {
        Ok(record) => Json(record).into_response(),
        Err(error) => failure(error),
      },
      None => (
        StatusCode::CONFLICT,
        "metadata version conflict or topology regression",
      )
        .into_response(),
    },
    Err(error) => failure(error),
  }
}
