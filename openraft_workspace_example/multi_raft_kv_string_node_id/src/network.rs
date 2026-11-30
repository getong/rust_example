use std::future::Future;

use openraft::{
  OptionalSend,
  alias::SnapshotOf,
  error::{RPCError, ReplicationClosed, StreamingError},
  network::{Backoff, RPCOption, RaftNetworkFactory},
  raft::{
    AppendEntriesRequest, AppendResult, SnapshotResponse, TransferLeaderRequest,
    TransferLeaderResponse, VoteRequest, VoteResponse,
  },
};
use openraft_legacy::network_v1::AppendEntriesResponse;
use openraft_multi::{GroupNetworkAdapter, GroupNetworkFactory, GroupRouter};

use crate::{GroupId, NodeId, TypeConfig, router::Router, typ};

impl GroupRouter<TypeConfig, GroupId> for Router {
  type SnapshotData = typ::SnapshotData;

  async fn append_entries(
    &self,
    target: NodeId,
    group_id: GroupId,
    rpc: AppendEntriesRequest<TypeConfig>,
    _option: RPCOption,
  ) -> Result<AppendResult<TypeConfig>, RPCError<TypeConfig>> {
    let last_log_id = rpc.last_log_id();
    let prev_log_id = rpc.prev_log_id.clone();
    let response: AppendEntriesResponse<TypeConfig> = self
      .send(target, &group_id, "/raft/append", rpc)
      .await
      .map_err(RPCError::Unreachable)?;
    Ok(response.into_append_result(prev_log_id, last_log_id))
  }

  async fn vote(
    &self,
    target: NodeId,
    group_id: GroupId,
    rpc: VoteRequest<TypeConfig>,
    _option: RPCOption,
  ) -> Result<VoteResponse<TypeConfig>, RPCError<TypeConfig>> {
    self
      .send(target, &group_id, "/raft/vote", rpc)
      .await
      .map_err(RPCError::Unreachable)
  }

  async fn pre_vote(
    &self,
    target: NodeId,
    group_id: GroupId,
    rpc: VoteRequest<TypeConfig>,
    _option: RPCOption,
  ) -> Result<VoteResponse<TypeConfig>, RPCError<TypeConfig>> {
    self
      .send(target, &group_id, "/raft/pre-vote", rpc)
      .await
      .map_err(RPCError::Unreachable)
  }

  async fn full_snapshot(
    &self,
    target: NodeId,
    group_id: GroupId,
    vote: typ::Vote,
    snapshot: SnapshotOf<TypeConfig, Self::SnapshotData>,
    _cancel: impl Future<Output = ReplicationClosed> + OptionalSend + 'static,
    _option: RPCOption,
  ) -> Result<SnapshotResponse<TypeConfig>, StreamingError<TypeConfig>> {
    // Extract inner Vec<u8> from Cursor for serialization
    let data: Vec<u8> = snapshot.snapshot.into_inner();
    self
      .send(
        target,
        &group_id,
        "/raft/snapshot",
        (vote, snapshot.meta, data),
      )
      .await
      .map_err(StreamingError::Unreachable)
  }

  async fn transfer_leader(
    &self,
    target: NodeId,
    group_id: GroupId,
    req: TransferLeaderRequest<TypeConfig>,
    _option: RPCOption,
  ) -> Result<TransferLeaderResponse<TypeConfig>, RPCError<TypeConfig>> {
    self
      .send(target, &group_id, "/raft/transfer_leader", req)
      .await
      .map_err(RPCError::Unreachable)
  }

  fn backoff(&self) -> Option<Backoff> {
    Some(Backoff::new(std::iter::repeat(
      std::time::Duration::from_millis(500),
    )))
  }
}

/// Network factory that creates `GroupNetworkAdapter` instances.
pub type NetworkFactory = GroupNetworkFactory<Router, GroupId>;

impl RaftNetworkFactory<TypeConfig> for NetworkFactory {
  /// The network type is `GroupNetworkAdapter` binding (Router, target, group_id).
  type Network = GroupNetworkAdapter<TypeConfig, GroupId, Router>;

  async fn new_client(&mut self, target: NodeId, _node: &openraft::BasicNode) -> Self::Network {
    GroupNetworkAdapter::new(self.factory.clone(), target, self.group_id.clone())
  }
}
