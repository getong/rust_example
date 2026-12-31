use std::future::Future;

use openraft::{
  BasicNode, RaftNetworkFactory,
  network::{RPCOption, v2::RaftNetworkV2},
};
use openraft_multi::{GroupNetworkAdapter, GroupNetworkFactory, GroupRouter};

use crate::{
  GroupId, NodeId, TypeConfig, Unreachable,
  network::{
    raft_bridge::{P2PRaftNetwork, P2PRaftNetworkWrapper},
    rpc::{RaftRpcRequest, RaftRpcResponse},
    transport::Libp2pNetworkFactory,
  },
  typ::{
    AppendEntriesRequest, RPCError, Snapshot, SnapshotResponse, StreamingError, Vote, VoteRequest,
    VoteResponse,
  },
};

#[derive(Clone)]
pub struct MultiRaftNetworkFactory(GroupNetworkFactory<Libp2pNetworkFactory, GroupId>);

impl MultiRaftNetworkFactory {
  pub fn new(network: Libp2pNetworkFactory, group_id: GroupId) -> Self {
    Self(GroupNetworkFactory::new(network, group_id))
  }
}

impl RaftNetworkFactory<TypeConfig> for MultiRaftNetworkFactory {
  type Network = GroupNetworkAdapter<TypeConfig, GroupId, Libp2pNetworkFactory>;

  async fn new_client(&mut self, target: NodeId, node: &BasicNode) -> Self::Network {
    if let Err(error) = self
      .0
      .factory
      .register_node(target.clone(), &node.addr)
      .await
    {
      tracing::warn!(%target, error = crate::network::logging::redacted(&error), "failed to register shard replica address");
    }
    GroupNetworkAdapter::new(self.0.factory.clone(), target, self.0.group_id.clone())
  }
}

struct RoutedNetwork {
  network: Libp2pNetworkFactory,
  target: NodeId,
  group_id: GroupId,
}

#[async_trait::async_trait]
impl P2PRaftNetwork for RoutedNetwork {
  fn target(&self) -> &NodeId {
    &self.target
  }
  fn group_id(&self) -> &GroupId {
    &self.group_id
  }
  async fn send_request(
    &self,
    target: &NodeId,
    request: RaftRpcRequest,
  ) -> Result<RaftRpcResponse, Unreachable> {
    self.network.request(target.clone(), request).await
  }
}

fn routed(
  network: &Libp2pNetworkFactory,
  target: NodeId,
  group_id: GroupId,
) -> P2PRaftNetworkWrapper<RoutedNetwork> {
  P2PRaftNetworkWrapper::new(RoutedNetwork {
    network: network.clone(),
    target,
    group_id,
  })
}

impl GroupRouter<TypeConfig, GroupId> for Libp2pNetworkFactory {
  type SnapshotData = crate::SnapshotData;

  async fn append_entries(
    &self,
    target: NodeId,
    group_id: GroupId,
    rpc: AppendEntriesRequest,
    option: RPCOption,
  ) -> Result<openraft::raft::AppendResult<TypeConfig>, RPCError> {
    routed(self, target, group_id)
      .append_entries(rpc, option)
      .await
  }

  async fn vote(
    &self,
    target: NodeId,
    group_id: GroupId,
    rpc: VoteRequest,
    option: RPCOption,
  ) -> Result<VoteResponse, RPCError> {
    routed(self, target, group_id).vote(rpc, option).await
  }

  async fn pre_vote(
    &self,
    target: NodeId,
    group_id: GroupId,
    rpc: VoteRequest,
    option: RPCOption,
  ) -> Result<VoteResponse, RPCError> {
    routed(self, target, group_id).pre_vote(rpc, option).await
  }

  async fn full_snapshot(
    &self,
    target: NodeId,
    group_id: GroupId,
    vote: Vote,
    snapshot: Snapshot,
    cancel: impl Future<Output = openraft::error::ReplicationClosed> + openraft::OptionalSend + 'static,
    option: RPCOption,
  ) -> Result<SnapshotResponse, StreamingError> {
    routed(self, target, group_id)
      .full_snapshot(vote, snapshot, cancel, option)
      .await
  }
}
