//! Inbound/outbound request-response event handling for the unified RPC
//! protocol.

use std::sync::Arc;

use libp2p::{Swarm, request_response};
use tokio::sync::Semaphore;

use crate::{
  network::{
    dispatcher::SwarmRequestDispatcher,
    rpc::{RaftRpcResponse, UnifiedRpcRequest, UnifiedRpcResponse},
    swarm::{
      Behaviour, ClusterError, client::CommandSenders, commands::Command, state::PendingRpcTable,
    },
  },
  proto::raft_kv::{ErrorResponse, RaftKvResponse, raft_kv_response::Op as KvResponseOp},
};

pub(crate) fn handle_rpc_event(
  swarm: &mut Swarm<Behaviour>,
  dispatcher: Arc<dyn SwarmRequestDispatcher>,
  cmd_tx: &CommandSenders,
  dispatch_limit: Arc<Semaphore>,
  bulk_dispatch_limit: Arc<Semaphore>,
  pending_rpc: &mut PendingRpcTable,
  event: request_response::Event<UnifiedRpcRequest, UnifiedRpcResponse>,
) {
  match event {
    request_response::Event::Message { message, .. } => match message {
      request_response::Message::Request {
        request, channel, ..
      } => {
        let bulk = request.is_bulk();
        let dispatch_limit = select_dispatch_limit(&request, dispatch_limit, bulk_dispatch_limit);
        // Backpressure: when every dispatch permit is busy, non-raft
        // callers get an immediate typed "busy" signal (or a fast failure)
        // instead of queueing unboundedly in memory — they retry with
        // their own backoff. Raft core requests are exempt: they are
        // rate-bounded by raft itself and rejecting a vote or heartbeat
        // would destabilize the group, so they queue on the semaphore.
        let permit = match dispatch_limit.clone().try_acquire_owned() {
          Ok(permit) => Some(permit),
          Err(_) => {
            metrics::counter!("rpc_inbound_shed_total").increment(1);
            match &request {
              UnifiedRpcRequest::Raft(_) if bulk => {
                if swarm
                  .behaviour_mut()
                  .rpc
                  .send_response(
                    channel,
                    UnifiedRpcResponse::Raft(RaftRpcResponse::Error(
                      "bulk synchronization busy; retry with backoff".into(),
                    )),
                  )
                  .is_err()
                {
                  metrics::counter!("rpc_inbound_busy_response_dropped_total").increment(1);
                }
                return;
              }
              UnifiedRpcRequest::Raft(_) => None,
              UnifiedRpcRequest::Kv(_) => {
                let _ = swarm.behaviour_mut().rpc.send_response(
                  channel,
                  UnifiedRpcResponse::Kv(kv_error_response("server busy; retry with backoff")),
                );
                return;
              }
              // tarpc envelopes carry no cheap error constructor here;
              // dropping the channel fails the request on the caller side
              // immediately, and both protocols already retry.
              UnifiedRpcRequest::SqliteSync(_) | UnifiedRpcRequest::Task(_) => return,
              UnifiedRpcRequest::WasmSync(_) => {
                let _ = swarm.behaviour_mut().rpc.send_response(
                  channel,
                  UnifiedRpcResponse::WasmSync(crate::wasm_sync::WasmSyncResponse::Error(
                    "server busy; retry with backoff".to_string(),
                  )),
                );
                return;
              }
            }
          }
        };

        let dispatcher = dispatcher.clone();
        let tx = cmd_tx.clone();
        let dispatch_limit = dispatch_limit.clone();
        tokio::spawn(async move {
          // Raft fallback path: no permit was free, so wait for one inside
          // the task — the swarm loop itself never blocks. The semaphore is
          // never closed, so acquire cannot fail.
          let permit = match permit {
            Some(permit) => permit,
            None => match dispatch_limit.acquire_owned().await {
              Ok(permit) => permit,
              Err(_) => return,
            },
          };
          let resp = dispatch_unified_request(dispatcher.as_ref(), request).await;
          drop(permit);
          let _ = tx
            .for_response(&resp)
            .send(Command::RpcRespond { channel, resp })
            .await;
        });
      }
      request_response::Message::Response {
        request_id,
        response,
      } => {
        pending_rpc.complete(&request_id, Ok(response));
      }
    },
    request_response::Event::OutboundFailure {
      request_id, error, ..
    } => {
      pending_rpc.complete(
        &request_id,
        Err(ClusterError::Network(format!("outbound failure: {error}"))),
      );
    }
    request_response::Event::InboundFailure { .. } => {}
    request_response::Event::ResponseSent { .. } => {}
  }
}

fn select_dispatch_limit(
  request: &UnifiedRpcRequest,
  foreground: Arc<Semaphore>,
  bulk: Arc<Semaphore>,
) -> Arc<Semaphore> {
  if request.is_bulk() { bulk } else { foreground }
}

/// Route an inbound unified request to the matching dispatcher handler and
/// wrap the reply in the same kind's response variant.
pub(crate) async fn dispatch_unified_request(
  dispatcher: &dyn SwarmRequestDispatcher,
  request: UnifiedRpcRequest,
) -> UnifiedRpcResponse {
  match request {
    UnifiedRpcRequest::Raft(req) => UnifiedRpcResponse::Raft(dispatcher.handle_raft(req).await),
    UnifiedRpcRequest::Kv(req) => UnifiedRpcResponse::Kv(dispatcher.handle_kv(req).await),
    UnifiedRpcRequest::SqliteSync(req) => {
      UnifiedRpcResponse::SqliteSync(dispatcher.handle_sqlite_sync(req).await)
    }
    UnifiedRpcRequest::Task(req) => UnifiedRpcResponse::Task(dispatcher.handle_task_rpc(req).await),
    UnifiedRpcRequest::WasmSync(req) => {
      UnifiedRpcResponse::WasmSync(dispatcher.handle_wasm_sync(req).await)
    }
  }
}

pub(crate) fn kv_error_response(message: impl Into<String>) -> RaftKvResponse {
  RaftKvResponse {
    op: Some(KvResponseOp::Error(ErrorResponse {
      message: message.into(),
      leader_id: String::new(),
    })),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{
    NodeId,
    network::rpc::{RaftRpcOp, RaftRpcRequest},
    proto::raft_kv::{GetValueRequest, RaftKvRequest, ShardAdminRequest, raft_kv_request::Op},
    typ::{AppendEntriesRequest, SnapshotMeta, Vote},
  };

  fn raft(op: RaftRpcOp) -> UnifiedRpcRequest {
    UnifiedRpcRequest::Raft(RaftRpcRequest {
      group_id: "users".into(),
      op,
    })
  }

  #[tokio::test]
  async fn saturated_bulk_dispatch_keeps_heartbeats_votes_and_business_reads_available() {
    let foreground = Arc::new(Semaphore::new(1));
    let bulk = Arc::new(Semaphore::new(1));
    let vote = Vote::new(1, NodeId::from("leader"));
    let snapshot = raft(RaftRpcOp::FullSnapshot {
      vote: vote.clone(),
      meta: SnapshotMeta::default(),
      data: vec![0; 1024],
    });
    let snapshot_permit = select_dispatch_limit(&snapshot, foreground.clone(), bulk.clone())
      .try_acquire_owned()
      .unwrap();
    let heartbeat = raft(RaftRpcOp::AppendEntries(AppendEntriesRequest {
      vote: vote.clone(),
      prev_log_id: None,
      entries: Vec::new(),
      leader_commit: None,
    }));
    let vote_request = raft(RaftRpcOp::Vote(crate::typ::VoteRequest {
      vote,
      last_log_id: None,
      leadership_transfer_from: None,
    }));
    let read = UnifiedRpcRequest::Kv(RaftKvRequest {
      group_id: "users".into(),
      local_physical: false,
      op: Some(Op::Get(GetValueRequest { key: "key".into() })),
    });
    for request in [heartbeat, vote_request, read] {
      let permit = select_dispatch_limit(&request, foreground.clone(), bulk.clone())
        .try_acquire_owned()
        .expect("bulk sync must not consume foreground capacity");
      drop(permit);
    }
    for method in [
      "export_range",
      "import_batch",
      "import_migration_batch",
      "cutover_range",
    ] {
      let request = UnifiedRpcRequest::Kv(RaftKvRequest {
        group_id: "users".into(),
        local_physical: true,
        op: Some(Op::ShardAdmin(ShardAdminRequest {
          method: method.into(),
          payload: "{}".into(),
        })),
      });
      assert!(
        select_dispatch_limit(&request, foreground.clone(), bulk.clone())
          .try_acquire_owned()
          .is_err()
      );
    }
    drop(snapshot_permit);
    assert!(
      select_dispatch_limit(&snapshot, foreground, bulk)
        .try_acquire_owned()
        .is_ok()
    );
  }
}
