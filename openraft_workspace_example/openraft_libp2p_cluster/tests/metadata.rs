use std::{
  collections::BTreeMap,
  net::TcpListener,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  time::Duration,
};

use libp2p::{PeerId, identity};
use openraft::BasicNode;
use openraft_libp2p_cluster::{
  NodeId, http_client::JsonResponseExt, metadata::MetadataRecord, sharding::ShardLayout,
};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value, json};

struct Node {
  id: NodeId,
  port: u16,
  http_port: u16,
  directory: PathBuf,
  metadata: bool,
  child: Option<Child>,
}

impl Node {
  fn new(root: &Path, index: usize, reservations: &mut Vec<TcpListener>) -> Self {
    let listen = TcpListener::bind("127.0.0.1:0").unwrap();
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let directory = root.join(format!("node-{index}"));
    std::fs::create_dir(&directory).unwrap();
    let key = identity::Keypair::generate_ed25519();
    std::fs::write(directory.join("key"), key.to_protobuf_encoding().unwrap()).unwrap();
    let node = Self {
      id: NodeId::from(PeerId::from(key.public())),
      port: listen.local_addr().unwrap().port(),
      http_port: http.local_addr().unwrap().port(),
      directory,
      metadata: index < 3,
      child: None,
    };
    reservations.extend([listen, http]);
    node
  }

  fn url(&self, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", self.http_port)
  }

  fn address(&self) -> String {
    format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", self.port, self.id)
  }

  fn start(&mut self, bootstrap: &str, endpoints: &[String], layout: Option<&Path>) {
    let log = std::fs::OpenOptions::new()
      .create(true)
      .append(true)
      .open(self.directory.join("node.log"))
      .unwrap();
    let binary = if self.metadata {
      env!("CARGO_BIN_EXE_olpc-meta")
    } else {
      env!("CARGO_BIN_EXE_openraft_libp2p_cluster")
    };
    let mut command = Command::new(binary);
    command
      .args([
        "--id",
        self.id.as_str(),
        "--listen",
        &format!("/ip4/127.0.0.1/tcp/{}", self.port),
        "--http",
        &format!("127.0.0.1:{}", self.http_port),
        "--http-insecure-development",
        "--disable-sqlite-cache",
        "--no-tokio-console",
        "--raft-keepalive-ms",
        "100",
        "--raft-election-timeout-min-ms",
        "500",
        "--raft-election-timeout-max-ms",
        "1500",
        "--auto-heal-membership",
        "false",
        "--shard-split-keys",
        "0",
        "--disable-shard-auto-balance",
        "--shard-migration-cooldown-ms",
        "0",
      ])
      .arg("--db")
      .arg(self.directory.join("db"))
      .arg("--key")
      .arg(self.directory.join("key"));
    if self.metadata {
      if !bootstrap.is_empty() {
        command.args(["--bootstrap-node", bootstrap]);
      }
    } else {
      command.args(["--metadata-cluster", "shop"]);
      for endpoint in endpoints {
        command.args(["--metadata-node", endpoint]);
      }
      if let Some(layout) = layout {
        command.arg("--shard-layout").arg(layout);
      }
    }
    self.child = Some(
      command
        .env("RUST_LOG", "warn")
        .stdout(Stdio::from(log.try_clone().unwrap()))
        .stderr(Stdio::from(log))
        .spawn()
        .unwrap(),
    );
  }

  fn stop(&mut self) {
    if let Some(mut child) = self.child.take() {
      let _ = child.kill();
      let _ = child.wait();
    }
  }
}

impl Drop for Node {
  fn drop(&mut self) {
    self.stop();
  }
}

async fn get_until(
  client: &reqwest::Client,
  nodes: &[Node],
  path: &str,
  predicate: impl Fn(&Value) -> bool,
) -> (usize, Value) {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(75);
  loop {
    for (index, node) in nodes
      .iter()
      .enumerate()
      .filter(|(_, node)| node.child.is_some())
    {
      if let Ok(response) = client.get(node.url(path)).send().await
        && response.status().is_success()
        && let Ok(value) = response.sonic_json::<Value>().await
        && predicate(&value)
      {
        return (index, value);
      }
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "GET {path} timed out; logs: {:?}",
      nodes
        .iter()
        .map(|node| (
          &node.directory,
          std::fs::read_to_string(node.directory.join("node.log")).unwrap_or_default()
        ))
        .collect::<Vec<_>>()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
  }
}

async fn post_until(client: &reqwest::Client, node: &Node, path: &str, body: Value) -> Value {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
  let operation_key = uuid::Uuid::now_v7().to_string();
  let timestamp = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs()
    .to_string();
  loop {
    if let Ok(response) = client
      .post(node.url(path))
      .header("idempotency-key", &operation_key)
      .header("x-operation-timestamp", &timestamp)
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(sonic_rs::to_vec(&body).unwrap())
      .send()
      .await
      && response.status().is_success()
      && let Ok(value) = response.sonic_json::<Value>().await
      && value["ok"] == true
    {
      return value;
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "POST {path} timed out: {}",
      std::fs::read_to_string(node.directory.join("node.log")).unwrap()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
  }
}

#[tokio::test]
async fn metadata_replicates_fails_over_and_bootstraps_split_data_after_full_restart() {
  let directory = tempfile::tempdir().unwrap();
  let mut reservations = Vec::new();
  let mut nodes: Vec<_> = (0 .. 4)
    .map(|index| Node::new(directory.path(), index, &mut reservations))
    .collect();
  let bootstrap = format!("{}={}", nodes[0].id, nodes[0].address());
  let endpoints: Vec<_> = nodes[.. 3].iter().map(|node| node.url("")).collect();
  let members = BTreeMap::from([(
    nodes[3].id.clone(),
    BasicNode {
      addr: nodes[3].address(),
    },
  )]);
  let layout = ShardLayout {
    groups: BTreeMap::from([("tasks".into(), members.clone()), ("users".into(), members)]),
  };
  let layout_path = directory.path().join("layout.json");
  std::fs::write(&layout_path, sonic_rs::to_vec(&layout).unwrap()).unwrap();
  drop(reservations);
  let client = reqwest::Client::builder()
    .timeout(Duration::from_secs(5))
    .build()
    .unwrap();
  for node in &mut nodes[.. 3] {
    node.start(&bootstrap, &[], None);
  }
  get_until(&client, &nodes[.. 3], "/openraft/nodes", |value| {
    value["groups"][0]["voters"] == 3
  })
  .await;
  let (_, groups) = get_until(&client, &nodes[.. 3], "/groups", |_| true).await;
  assert_eq!(groups["groups"], json!(["metadata"]));
  nodes[3].start("", &endpoints, Some(&layout_path));
  let (leader, record) = get_until(&client, &nodes[.. 3], "/metadata/shop", |value| {
    value["version"].as_u64().is_some()
  })
  .await;
  assert_eq!(record["layout"], sonic_rs::to_value(&layout).unwrap());
  let mut update = record;
  update["expected_version"] = update["version"].clone();
  update["config"] = json!({"owner": "integration", "schemas": {"users": {"primary_key": "id"}}});
  assert!(
    client
      .post(nodes[leader].url("/metadata/shop"))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(sonic_rs::to_vec(&update).unwrap())
      .send()
      .await
      .unwrap()
      .status()
      .is_success()
  );
  assert_eq!(
    client
      .post(nodes[leader].url("/metadata/shop"))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(sonic_rs::to_vec(&update).unwrap())
      .send()
      .await
      .unwrap()
      .status(),
    reqwest::StatusCode::CONFLICT
  );
  for (key, value) in [("a", "Alice"), ("z", "Zoe")] {
    post_until(
      &client,
      &nodes[3],
      "/write",
      json!({"group_id":"users", "key":key, "value":value}),
    )
    .await;
  }
  post_until(
    &client,
    &nodes[3],
    "/shards/split",
    json!({"group_id":"users", "key":"m"}),
  )
  .await;
  let (_, record) = get_until(&client, &nodes[.. 3], "/metadata/shop", |value| {
    value["topology"]["groups"]
      .as_object()
      .is_some_and(|groups| groups.len() == 3)
      && value["topology"]["migrations"]
        .as_array()
        .is_some_and(|values| values.is_empty())
      && value["topology"]["pending_cleanup"]
        .as_array()
        .is_some_and(|values| values.is_empty())
  })
  .await;
  assert_eq!(record["config"]["owner"], "integration");
  let retired = record["topology"]["groups"]
    .as_object()
    .unwrap()
    .iter()
    .map(|(group, _)| group)
    .find(|group| *group != "tasks" && *group != "users")
    .unwrap()
    .to_owned();
  let merged = post_until(
    &client,
    &nodes[3],
    "/shards/merge",
    json!({"source_group":retired, "target_group":"users", "wait":true,"wait_timeout_ms":60000}),
  )
  .await;
  assert_eq!(merged["completed"], true);
  let (_, merged_record) = get_until(&client, &nodes[.. 3], "/metadata/shop", |value| {
    value["topology"]["groups"]
      .as_object()
      .is_some_and(|groups| groups.len() == 2)
      && value["topology"]["pending_cleanup"]
        .as_array()
        .is_some_and(|values| values.is_empty())
      && value["topology"]["retired_groups"]
        .as_array()
        .is_some_and(|groups| groups.iter().any(|group| group == retired.as_str()))
  })
  .await;
  assert_eq!(merged_record["config"]["owner"], "integration");
  post_until(
    &client,
    &nodes[3],
    "/shards/split",
    json!({"group_id":"users", "key":"m", "wait":true, "wait_timeout_ms":60000}),
  )
  .await;
  let (_, record) = get_until(&client, &nodes[.. 3], "/metadata/shop", |value| {
    value["topology"]["groups"]
      .as_object()
      .is_some_and(|groups| groups.len() == 3 && !groups.contains_key(&retired))
      && value["topology"]["migrations"]
        .as_array()
        .is_some_and(|values| values.is_empty())
      && value["topology"]["pending_cleanup"]
        .as_array()
        .is_some_and(|values| values.is_empty())
  })
  .await;
  assert_eq!(record["config"]["owner"], "integration");
  let (_, catalog) = get_until(&client, &nodes[.. 3], "/metadata", |value| value.is_array()).await;
  assert_eq!(catalog.as_array().unwrap().len(), 1);
  let (leader, _) = get_until(&client, &nodes[.. 3], "/metadata/shop", |_| true).await;
  nodes[leader].stop();
  let (_, recovered) = get_until(&client, &nodes[.. 3], "/metadata/shop", |_| true).await;
  assert_eq!(recovered, record);
  for node in &mut nodes {
    node.stop();
  }
  for node in &mut nodes[.. 3] {
    node.start("", &[], None);
  }
  let (_, restored) = get_until(&client, &nodes[.. 3], "/metadata/shop", |_| true).await;
  assert_eq!(restored, record);
  let restored: MetadataRecord = sonic_rs::from_value(&restored).unwrap();
  assert_eq!(restored.topology.groups.len(), 3);
  nodes[3].start("", &endpoints, None);
  for (key, expected) in [("a", "Alice"), ("z", "Zoe")] {
    let value = post_until(
      &client,
      &nodes[3],
      "/read",
      json!({"group_id":"users", "key":key}),
    )
    .await;
    assert_eq!(value["value"], expected);
  }
  for node in &mut nodes[.. 3] {
    node.stop();
  }
  nodes[3].stop();
  nodes[3].start("", &endpoints, None);
  let value = post_until(
    &client,
    &nodes[3],
    "/read",
    json!({"group_id":"users", "key":"z"}),
  )
  .await;
  assert_eq!(value["value"], "Zoe");
}
