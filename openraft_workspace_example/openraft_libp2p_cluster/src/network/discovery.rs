use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, ensure};
use rocksdb::{DB, IteratorMode, Options};
use serde::{Deserialize, Serialize};

use crate::{NodeId, network::transport::parse_p2p_addr};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DiscoveredNode {
  pub node_id: NodeId,
  pub addr: String,
  pub shard_layout_id: String,
}

impl DiscoveredNode {
  pub fn validate(&self) -> anyhow::Result<()> {
    let (peer, _) = parse_p2p_addr(&self.addr)?;
    ensure!(
      self.node_id.as_str() == peer.to_string(),
      "discovered node id does not match peer id"
    );
    Ok(())
  }
}

pub(crate) struct DiscoveryStore {
  db: DB,
}

impl DiscoveryStore {
  pub fn open(db_dir: &Path) -> anyhow::Result<Self> {
    let mut options = Options::default();
    options.create_if_missing(true);
    options.set_max_open_files(32);
    let db =
      DB::open(&options, db_dir.join("discovery")).context("open persistent peer discovery")?;
    Ok(Self { db })
  }

  pub fn load(&self) -> anyhow::Result<BTreeMap<NodeId, DiscoveredNode>> {
    let mut nodes = BTreeMap::new();
    for entry in self.db.iterator(IteratorMode::Start) {
      let (key, value) = entry.context("read persistent peer discovery")?;
      let node: DiscoveredNode = sonic_rs::from_slice(&value).context("decode discovered node")?;
      node.validate()?;
      ensure!(
        key.as_ref() == node.node_id.as_str().as_bytes(),
        "discovery key does not match node id"
      );
      nodes.insert(node.node_id.clone(), node);
    }
    Ok(nodes)
  }

  pub fn remember(&self, node: &DiscoveredNode) -> anyhow::Result<()> {
    node.validate()?;
    let value = sonic_rs::to_vec(node).context("encode discovered node")?;
    self
      .db
      .put(node.node_id.as_str().as_bytes(), value)
      .context("persist discovered node")
  }

  pub fn forget(&self, node_id: &NodeId) -> anyhow::Result<()> {
    self
      .db
      .delete(node_id.as_str().as_bytes())
      .context("forget discovered node")
  }
}

#[cfg(test)]
mod tests {
  use libp2p::{PeerId, identity};

  use super::*;

  #[test]
  fn discovery_survives_reopen_and_removal() {
    let directory = tempfile::tempdir().unwrap();
    let peer = PeerId::from(identity::Keypair::generate_ed25519().public());
    let mut node = DiscoveredNode {
      node_id: peer.into(),
      addr: format!("/ip4/127.0.0.1/tcp/4101/p2p/{peer}"),
      shard_layout_id: "layout-1".into(),
    };
    {
      let store = DiscoveryStore::open(directory.path()).unwrap();
      store.remember(&node).unwrap();
      node.addr = format!("/ip4/127.0.0.1/tcp/4102/p2p/{peer}");
      store.remember(&node).unwrap();
    }
    {
      let store = DiscoveryStore::open(directory.path()).unwrap();
      assert_eq!(store.load().unwrap()[&node.node_id], node);
      store.forget(&node.node_id).unwrap();
    }
    assert!(
      DiscoveryStore::open(directory.path())
        .unwrap()
        .load()
        .unwrap()
        .is_empty()
    );
  }

  #[test]
  fn rejects_mismatched_identity() {
    let peer = PeerId::from(identity::Keypair::generate_ed25519().public());
    let node = DiscoveredNode {
      node_id: NodeId::new("another-node"),
      addr: format!("/ip4/127.0.0.1/tcp/4101/p2p/{peer}"),
      shard_layout_id: String::new(),
    };
    assert!(node.validate().is_err());
  }
}
