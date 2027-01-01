use std::{
  collections::{BTreeMap, BTreeSet},
  net::TcpListener,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  time::Duration,
};

use libp2p::{PeerId, identity};
use openraft::BasicNode;
use openraft_libp2p_cluster::{NodeId, http_client::JsonResponseExt, sharding::ShardLayout};
use sonic_rs::{JsonContainerTrait, JsonValueTrait, Value, json};

struct Node {
  id: NodeId,
  port: u16,
  http_port: u16,
  directory: PathBuf,
  trusted_peer_args: Vec<String>,
  child: Option<Child>,
}

impl Node {
  fn start(&mut self, layout: &Path, extra_args: &[String]) {
    let log = std::fs::OpenOptions::new()
      .create(true)
      .append(true)
      .open(self.directory.join("node.log"))
      .unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_openraft_libp2p_cluster"));
    cmd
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
      ])
      .arg("--db")
      .arg(self.directory.join("db"))
      .arg("--key")
      .arg(self.directory.join("key"))
      .arg("--shard-layout")
      .arg(layout)
      .args(&self.trusted_peer_args)
      .args(extra_args)
      .env("RUST_LOG", "error,openraft_libp2p_cluster::sharding=info")
      .stdout(Stdio::from(log.try_clone().unwrap()))
      .stderr(Stdio::from(log));
    self.child = Some(cmd.spawn().unwrap());
  }

  fn stop(&mut self) {
    if let Some(mut child) = self.child.take() {
      let _ = child.kill();
      let _ = child.wait();
    }
  }

  fn url(&self, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", self.http_port)
  }

  fn multiaddr(&self) -> String {
    format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", self.port, self.id)
  }
}

impl Drop for Node {
  fn drop(&mut self) {
    self.stop();
  }
}

struct Cluster {
  directory: PathBuf,
  nodes: Vec<Node>,
}

impl std::ops::Deref for Cluster {
  type Target = [Node];

  fn deref(&self) -> &[Node] {
    &self.nodes
  }
}

impl std::ops::DerefMut for Cluster {
  fn deref_mut(&mut self) -> &mut [Node] {
    &mut self.nodes
  }
}

impl Drop for Cluster {
  fn drop(&mut self) {
    for node in &mut self.nodes {
      node.stop();
    }
    if std::thread::panicking() {
      eprintln!("preserving node logs at {}", self.directory.display());
      for (idx, node) in self.nodes.iter().enumerate() {
        if let Ok(log) = std::fs::read_to_string(node.directory.join("node.log")) {
          let interesting: Vec<&str> = log
            .lines()
            .filter(|l| l.contains("sharding::") || l.contains("ERROR"))
            .collect();
          let start = interesting.len().saturating_sub(25);
          eprintln!(
            "=== node{idx} sharding log tail ===\n{}",
            interesting[start ..].join("\n")
          );
        }
      }
    } else {
      let _ = std::fs::remove_dir_all(&self.directory);
    }
  }
}

async fn spawn_cluster(
  layout_spec: &[(&str, &[usize])],
  extra: &[String],
) -> (Cluster, PathBuf, ShardLayout) {
  let count = 6;
  let directory = tempfile::tempdir().unwrap().keep();
  let mut reservations = Vec::new();
  let mut nodes = Vec::new();
  for index in 0 .. count {
    let listen = TcpListener::bind("127.0.0.1:0").unwrap();
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let key = identity::Keypair::generate_ed25519();
    let node_directory = directory.join(format!("node-{index}"));
    std::fs::create_dir(&node_directory).unwrap();
    std::fs::write(
      node_directory.join("key"),
      key.to_protobuf_encoding().unwrap(),
    )
    .unwrap();
    nodes.push(Node {
      id: NodeId::new(PeerId::from(key.public()).to_string()),
      port: listen.local_addr().unwrap().port(),
      http_port: http.local_addr().unwrap().port(),
      directory: node_directory,
      trusted_peer_args: Vec::new(),
      child: None,
    });
    reservations.push((listen, http));
  }
  let peers: Vec<_> = nodes
    .iter()
    .map(|node| (node.id.clone(), node.multiaddr()))
    .collect();
  for node in &mut nodes {
    for (peer_id, address) in &peers {
      if peer_id != &node.id {
        node
          .trusted_peer_args
          .extend(["--node".to_string(), format!("{peer_id}={address}")]);
      }
    }
  }
  let layout = ShardLayout {
    groups: layout_spec
      .iter()
      .map(|(name, indices)| {
        (
          (*name).to_string(),
          indices
            .iter()
            .map(|&i| (nodes[i].id.clone(), member(&nodes[i])))
            .collect(),
        )
      })
      .collect(),
  };
  layout.validate().unwrap();
  let layout_path = write_layout(&directory, &layout);
  for (node, reservation) in nodes.iter_mut().zip(reservations) {
    drop(reservation);
    node.start(&layout_path, extra);
  }
  (Cluster { directory, nodes }, layout_path, layout)
}

fn member(node: &Node) -> BasicNode {
  BasicNode {
    addr: node.multiaddr(),
  }
}

fn ids(slice: &[Node]) -> Vec<NodeId> {
  slice.iter().map(|n| n.id.clone()).collect()
}

fn write_layout(dir: &Path, layout: &ShardLayout) -> PathBuf {
  layout.validate().unwrap();
  let path = dir.join("layout.json");
  std::fs::write(&path, sonic_rs::to_vec(layout).unwrap()).unwrap();
  path
}

fn client() -> reqwest::Client {
  reqwest::Client::builder()
    .timeout(Duration::from_secs(90))
    .build()
    .unwrap()
}

fn migration_post(client: &reqwest::Client, url: impl reqwest::IntoUrl) -> reqwest::RequestBuilder {
  let timestamp = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_secs();
  client
    .post(url)
    .header("Idempotency-Key", uuid::Uuid::now_v7().to_string())
    .header("X-Operation-Timestamp", timestamp.to_string())
}

async fn post_until_ok(client: &reqwest::Client, url: &str, body: &Value) -> Value {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
  let request = migration_post(client, url)
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(body).unwrap());
  loop {
    let last_detail = match request.try_clone().unwrap().send().await {
      Ok(resp) => {
        let status = resp.status();
        match resp.text().await {
          Ok(text) => match sonic_rs::from_str::<Value>(&text) {
            Ok(value)
              if value["ok"] == true
                || (url.ends_with("/delete")
                  && value["ok"].is_boolean()
                  && value["error"].is_null()) =>
            {
              return value;
            }
            Ok(value) => format!("status {status} json {value}"),
            Err(_) => format!("status {status} non-json body {text:?}"),
          },
          Err(err) => format!("status {status} read body failed: {err}"),
        }
      }
      Err(err) => format!("request error: {err}"),
    };
    assert!(
      tokio::time::Instant::now() < deadline,
      "request to {url} did not succeed (last: {last_detail})"
    );
    tokio::time::sleep(Duration::from_millis(150)).await;
  }
}

async fn write_kv(
  client: &reqwest::Client,
  node: &Node,
  group: &str,
  key: &str,
  value: &str,
) -> Value {
  post_until_ok(
    client,
    &node.url("/write"),
    &json!({"group_id": group, "key": key, "value": value}),
  )
  .await
}

async fn read_kv(client: &reqwest::Client, node: &Node, group: &str, key: &str) -> Value {
  post_until_ok(
    client,
    &node.url("/read"),
    &json!({"group_id": group, "key": key}),
  )
  .await
}

async fn fetch_topology(client: &reqwest::Client, node: &Node) -> Option<Value> {
  let resp = client
    .get(node.url("/shards/topology"))
    .send()
    .await
    .ok()?
    .sonic_json::<Value>()
    .await
    .ok()?;
  if resp["ok"] == true && resp["topology"].is_object() {
    Some(resp["topology"].clone())
  } else {
    None
  }
}

async fn wait_topology<F>(
  client: &reqwest::Client,
  nodes: &[Node],
  desc: &str,
  timeout_secs: u64,
  mut pred: F,
) -> Value
where
  F: FnMut(&Value) -> bool,
{
  let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
  let mut last = None;
  while tokio::time::Instant::now() < deadline {
    for node in nodes {
      if let Some(topo) = fetch_topology(client, node).await {
        if pred(&topo) {
          return topo;
        }
        last = Some(topo);
      }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
  }
  panic!("timed out waiting for topology condition ({desc}); last={last:?}");
}

async fn local_groups(client: &reqwest::Client, node: &Node) -> BTreeSet<String> {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
  loop {
    if let Ok(response) = client.get(node.url("/groups")).send().await
      && response.status().is_success()
      && let Ok(body) = response.sonic_json::<Value>().await
      && let Some(groups) = body["groups"].as_array()
    {
      return groups
        .iter()
        .filter_map(|group| group.as_str().map(str::to_string))
        .collect();
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "node {} did not start its groups endpoint",
      node.id
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
}

async fn wait_local_group_presence(
  client: &reqwest::Client,
  node: &Node,
  group: &str,
  present: bool,
  timeout_secs: u64,
) {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
  loop {
    let groups = local_groups(client, node).await;
    if groups.contains(group) == present {
      let mut stable = true;
      for _ in 0 .. 3 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        if local_groups(client, node).await.contains(group) != present {
          stable = false;
          break;
        }
      }
      if stable {
        return;
      }
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "node {} local groups {groups:?} did not reach group {group} present={present}",
      node.id
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
  }
}

async fn group_leader_id(client: &reqwest::Client, node: &Node, group: &str) -> Option<String> {
  let resp: Value = client
    .get(node.url(&format!("/openraft/nodes?group_id={group}")))
    .send()
    .await
    .ok()?
    .sonic_json()
    .await
    .ok()?;
  let g = resp["groups"].as_array()?.first()?;
  if g["ok"] != true {
    return None;
  }
  g["leader_id"].as_str().map(str::to_string)
}

async fn wait_group_leader(
  client: &reqwest::Client,
  nodes: &[Node],
  group: &str,
  timeout_secs: u64,
) -> String {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
  loop {
    for node in nodes {
      if let Some(leader) = group_leader_id(client, node, group).await
        && nodes.iter().any(|n| n.id.as_str() == leader)
      {
        return leader;
      }
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "no leader found for group {group} within {timeout_secs}s"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
  }
}

async fn voter_set_on(
  client: &reqwest::Client,
  node: &Node,
  group: &str,
) -> Option<BTreeSet<String>> {
  let resp: Value = client
    .get(node.url(&format!("/openraft/nodes?group_id={group}")))
    .send()
    .await
    .ok()?
    .sonic_json()
    .await
    .ok()?;
  let g = resp["groups"].as_array()?.first()?;
  if g["ok"] != true || g["leader_id"].as_str() != Some(node.id.as_str()) {
    return None;
  }
  let mut voters = BTreeSet::new();
  for n in g["nodes"].as_array()? {
    if matches!(n["role"].as_str(), Some("leader" | "follower")) {
      voters.insert(n["node_id"].as_str()?.to_string());
    }
  }
  Some(voters)
}

async fn wait_voters(
  client: &reqwest::Client,
  nodes: &[Node],
  group: &str,
  expected: &BTreeSet<String>,
  timeout_secs: u64,
) {
  let expected_strings: BTreeSet<String> = expected.iter().cloned().collect();
  let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
  loop {
    for node in nodes {
      if let Some(voters) = voter_set_on(client, node, group).await
        && voters == expected_strings
      {
        return;
      }
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "voters for {group} did not become {expected_strings:?}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
  }
}

fn id_set(ids: &[String]) -> BTreeSet<String> {
  ids.iter().cloned().collect()
}

async fn physical_keys(
  client: &reqwest::Client,
  node: &Node,
  group: &str,
  prefix: &str,
) -> BTreeSet<String> {
  let mut keys = BTreeSet::new();
  let mut cursor = String::new();
  loop {
    let resp = client
      .get(node.url(&format!(
        "/rocksdb/entries?group_id={group}&cf=sm_data&prefix={prefix}{cursor}"
      )))
      .send()
      .await
      .unwrap();
    if !resp.status().is_success() {
      return keys;
    }
    let body: Value = resp.sonic_json().await.unwrap();
    keys.extend(
      body["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["key"].as_str())
        .filter(|key| !key.starts_with('\0') && !key.starts_with("hex: 00"))
        .map(str::to_string),
    );
    match body["next"].as_str() {
      Some(next) => cursor = format!("&cursor={next}"),
      None => return keys,
    }
  }
}

async fn cli_list_prefix(node: &Node, group: &str, prefix: &str) -> BTreeMap<String, String> {
  let addr = node.multiaddr();
  let group = group.to_string();
  let prefix_label = prefix.to_string();
  let prefix = prefix.to_string();
  let output = tokio::task::spawn_blocking(move || {
    Command::new(env!("CARGO_BIN_EXE_olpc-kv"))
      .args([
        "--addr",
        &addr,
        "--group",
        &group,
        "--timeout-secs",
        "30",
        "list-prefix",
        &prefix,
      ])
      .env("RUST_LOG", "off")
      .output()
      .unwrap()
  })
  .await
  .unwrap();
  assert!(
    output.status.success(),
    "olpc-kv failed: {}",
    String::from_utf8_lossy(&output.stderr)
  );
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(
    !stdout.contains("error:"),
    "olpc-kv returned error for prefix {prefix_label}: {stdout}"
  );
  let mut map = BTreeMap::new();
  for line in stdout.lines().filter(|l| !l.trim().is_empty()) {
    let (k, v) = line
      .split_once('=')
      .unwrap_or_else(|| panic!("unexpected list-prefix line: {line:?} in {stdout:?}"));
    assert!(
      !k.starts_with('\0'),
      "internal key leaked in list-prefix: {k}"
    );
    map.insert(k.to_string(), v.to_string());
  }
  map
}

fn topo_groups(topo: &Value) -> Vec<&Value> {
  topo["groups"]
    .as_object()
    .unwrap()
    .iter()
    .map(|(_, value)| value)
    .collect()
}

#[tokio::test]
async fn manual_split_subsplit_move_and_restart_preserve_data_and_routing() {
  let extra = vec!["--disable-shard-auto-balance".to_string()];
  let (mut cluster, layout_path, _) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("users", &[0, 1, 2]),
      ("orders", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let nodes = &mut cluster.nodes;

  let http = client();
  // Warm up: write via non-owner node 5.
  for i in 0 .. 80 {
    let key = format!("k{i:02}");
    let value = format!("v-{key}-{}", "bulk-value/".repeat(4096));
    write_kv(&http, &nodes[5], "users", &key, &value).await;
  }
  write_kv(&http, &nodes[0], "orders", "o-a", "order-a").await;

  // Reserved internal keys must not be readable or writable by clients.
  let reserved_read: Value = http
    .post(nodes[0].url("/read"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(&json!({"group_id":"users","key":"\u{0}__shard_topology"})).unwrap())
    .send()
    .await
    .unwrap()
    .sonic_json()
    .await
    .unwrap();
  assert_eq!(
    reserved_read["ok"], false,
    "internal key must not be exposed"
  );

  // Invalid admin requests are rejected with 4xx.
  for body in [
    json!({"group_id":"tasks","key":"m","wait":false}),
    json!({"group_id":"users","key":"\u{0}bad","wait":false}),
    json!({"group_id":"nonexistent","key":"m","wait":false}),
  ] {
    let status = migration_post(&http, nodes[1].url("/shards/split"))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(sonic_rs::to_vec(&body).unwrap())
      .send()
      .await
      .unwrap()
      .status();
    assert!(
      status.is_client_error(),
      "expected 4xx for {body}, got {status}"
    );
  }
  let move_tasks_status = migration_post(&http, nodes[1].url("/shards/move"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(
      sonic_rs::to_vec(&json!({"group_id":"tasks","target_nodes":ids(&nodes[1..4]),"wait":false}))
        .unwrap(),
    )
    .send()
    .await
    .unwrap()
    .status();
  assert!(move_tasks_status.is_client_error());

  let no_op_move_status = migration_post(&http, nodes[1].url("/shards/move"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(
      sonic_rs::to_vec(&json!({"group_id":"users","target_nodes":ids(&nodes[0..3]),"wait":false}))
        .unwrap(),
    )
    .send()
    .await
    .unwrap()
    .status();
  assert_eq!(no_op_move_status, reqwest::StatusCode::CONFLICT);

  // First split: users [None, k30) stays on 0..3; right half [k30, None) goes to 3..6.
  let split_resp = migration_post(&http, nodes[4].url("/shards/split"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(
      sonic_rs::to_vec(&json!({
        "group_id": "users",
        "key": "k30",
        "target_replicas": ids(&nodes[3..6]),
        "wait": true,
        "wait_timeout_ms": 60000,
      }))
      .unwrap(),
    )
    .send()
    .await
    .unwrap();
  let split_status = split_resp.status();
  let split_body: Value = split_resp.sonic_json().await.unwrap();
  assert_eq!(
    split_status,
    reqwest::StatusCode::OK,
    "split body: {split_body}"
  );
  assert_eq!(split_body["ok"], true);
  assert_eq!(split_body["completed"], true, "split body: {split_body}");
  let right_id = split_body["target_group"].as_str().unwrap().to_string();
  let migration_id = split_body["migration_id"].as_str().unwrap().to_string();

  let topo = wait_topology(&http, &nodes, "post-split topology", 30, |t| {
    t["groups"]["users"]["end"] == "k30" && t["groups"].get(&right_id).is_some()
  })
  .await;
  assert_eq!(topo["groups"][&right_id]["start"], "k30");
  assert!(topo["groups"][&right_id]["end"].is_null());

  let mut frozen_verification = None;
  for (replica, group, role, state) in [
    (0, "users", "source", "deleted"),
    (1, "users", "source", "deleted"),
    (2, "users", "source", "deleted"),
    (3, right_id.as_str(), "target", "completed"),
    (4, right_id.as_str(), "target", "completed"),
    (5, right_id.as_str(), "target", "completed"),
  ] {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let audit = loop {
      let page: Value = http
        .get(nodes[replica].url(&format!("/rocksdb/entries?group_id={group}&prefix=k")))
        .send()
        .await
        .unwrap()
        .sonic_json()
        .await
        .unwrap();
      let audit = page["migration_segments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|segment| segment["migration_id"].as_str() == Some(&migration_id));
      if let Some(audit) = audit.filter(|audit| audit["state"] == state) {
        break audit.clone();
      }
      assert!(
        tokio::time::Instant::now() < deadline,
        "audit on replica {replica}: {page}"
      );
      tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(audit["role"], role);
    assert_eq!(audit["verification"]["rows"], 50);
    if let Some(expected) = &frozen_verification {
      assert_eq!(&audit["verification"], expected);
    } else {
      frozen_verification = Some(audit["verification"].clone());
    }
  }

  let mut expected = BTreeMap::new();
  for i in 0 .. 80 {
    expected.insert(
      format!("k{i:02}"),
      format!("v-k{i:02}-{}", "bulk-value/".repeat(4096)),
    );
  }
  for (k, v, via) in [
    ("k29", "edge-left", 3),
    ("k30", "edge-mid", 5),
    ("k30a", "after-mid", 0),
    ("k05-new", "left-new", 2),
  ] {
    write_kv(&http, &nodes[via], "users", k, v).await;
    expected.insert(k.to_string(), v.to_string());
  }

  for via in [0, 3, 4, 5] {
    for (k, v) in &expected {
      let read = read_kv(&http, &nodes[via], "users", k).await;
      assert_eq!(
        read["value"].as_str(),
        Some(v.as_str()),
        "key {k} via node {via}"
      );
    }
  }

  // Verify Raft replication of imported batch to every target replica and source cleanup.
  for replica_idx in [3, 4, 5] {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
      let keys = physical_keys(&http, &nodes[replica_idx], &right_id, "k").await;
      if keys.contains("k30") && keys.contains("k79") && !keys.contains("k29") {
        break;
      }
      assert!(
        tokio::time::Instant::now() < deadline,
        "target replica {replica_idx} physical keys mismatch: {keys:?}"
      );
      tokio::time::sleep(Duration::from_millis(200)).await;
    }
  }
  let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
  loop {
    let src_keys = physical_keys(&http, &nodes[0], "users", "k").await;
    if src_keys.contains("k29") && !src_keys.contains("k30") && !src_keys.contains("k79") {
      break;
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "source group physical range not cleaned up: {src_keys:?}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
  }

  let list0 = cli_list_prefix(&nodes[0], "users", "k").await;
  let list3 = cli_list_prefix(&nodes[3], "users", "k").await;
  assert_eq!(list0, expected);
  assert_eq!(list3, expected);

  // Second split of the right sub-group: [k60, None) -> new group on [0, 1, 5].
  let subsplit_resp = migration_post(&http, nodes[2].url("/shards/split"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(
      sonic_rs::to_vec(&json!({
        "group_id": right_id,
        "key": "k60",
        "target_replicas": [nodes[0].id, nodes[1].id, nodes[5].id],
        "wait": true,
        "wait_timeout_ms": 60000,
      }))
      .unwrap(),
    )
    .send()
    .await
    .unwrap();
  let subsplit_status = subsplit_resp.status();
  let subsplit_body: Value = subsplit_resp.sonic_json().await.unwrap();
  assert_eq!(
    subsplit_status,
    reqwest::StatusCode::OK,
    "subsplit body: {subsplit_body}"
  );
  assert_eq!(subsplit_body["completed"], true, "{subsplit_body}");
  let right2_id = subsplit_body["target_group"].as_str().unwrap().to_string();
  assert_ne!(right2_id, right_id);

  wait_topology(&http, &nodes, "sub-split committed", 30, |t| {
    t["groups"].get(&right2_id).is_some()
      && t["migrations"].as_array().is_some_and(|m| m.is_empty())
  })
  .await;

  assert_eq!(cli_list_prefix(&nodes[4], "users", "k").await, expected);
  assert_eq!(cli_list_prefix(&nodes[0], "users", "k3").await.len(), 11); // k30..=k39 plus k30a

  // Move right_id (currently 3,4,5) to [0,4,5], dropping node 3.
  let move1 = migration_post(&http, nodes[1].url("/shards/move"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(
      sonic_rs::to_vec(&json!({
        "group_id": right_id,
        "target_nodes": [nodes[0].id, nodes[4].id, nodes[5].id],
        "wait": true,
        "wait_timeout_ms": 60000,
      }))
      .unwrap(),
    )
    .send()
    .await
    .unwrap();
  assert_eq!(move1.status(), reqwest::StatusCode::OK);
  assert_eq!(
    move1.sonic_json::<Value>().await.unwrap()["completed"],
    true
  );

  let expected_v1 = id_set(&[
    nodes[0].id.to_string(),
    nodes[4].id.to_string(),
    nodes[5].id.to_string(),
  ]);
  wait_voters(&http, &nodes, &right_id, &expected_v1, 30).await;
  let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
  loop {
    let g3 = local_groups(&http, &nodes[3]).await;
    let g0 = local_groups(&http, &nodes[0]).await;
    if !g3.contains(&right_id) && g0.contains(&right_id) {
      break;
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "removed replica on node 3 did not shut down: n3={g3:?} n0={g0:?}"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
  }

  // Move right2_id from [0,1,5] to [1,2,4], exercising add of non-member node 2 and removal of node
  // 0.
  let move2 = migration_post(&http, nodes[3].url("/shards/move"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(
      sonic_rs::to_vec(&json!({
        "group_id": right2_id,
        "target_nodes": [nodes[1].id, nodes[2].id, nodes[4].id],
        "wait": true,
        "wait_timeout_ms": 60000,
      }))
      .unwrap(),
    )
    .send()
    .await
    .unwrap();
  assert_eq!(move2.status(), reqwest::StatusCode::OK);
  assert_eq!(
    move2.sonic_json::<Value>().await.unwrap()["completed"],
    true
  );
  let expected_v2 = id_set(&[
    nodes[1].id.to_string(),
    nodes[2].id.to_string(),
    nodes[4].id.to_string(),
  ]);
  wait_voters(&http, &nodes, &right2_id, &expected_v2, 30).await;

  // Node 3 now holds neither users subgroup replica. All data must remain readable/writable.
  for (k, v) in &expected {
    let read = read_kv(&http, &nodes[4], "users", k).await;
    assert_eq!(read["value"].as_str(), Some(v.as_str()));
  }
  write_kv(&http, &nodes[3], "users", "k75-after-move", "post-move").await;
  expected.insert("k75-after-move".to_string(), "post-move".to_string());
  assert_eq!(cli_list_prefix(&nodes[2], "users", "k").await, expected);
  assert_eq!(
    topo_groups(&fetch_topology(&http, &nodes[0]).await.unwrap()).len(),
    5
  );

  // Full cluster restart: topology cache + Raft-persisted topology must recover cleanly.
  let pre_restart_version = fetch_topology(&http, &nodes[0]).await.unwrap()["version"]
    .as_u64()
    .unwrap();
  for node in nodes.iter_mut() {
    node.stop();
  }
  for node in nodes.iter_mut() {
    node.start(&layout_path, &extra);
  }

  wait_topology(&http, &nodes, "topology restored after restart", 60, |t| {
    t["version"].as_u64().unwrap_or(0) >= pre_restart_version
      && t["groups"].get(&right2_id).is_some()
      && t["migrations"].as_array().is_some_and(|m| m.is_empty())
  })
  .await;

  wait_local_group_presence(&http, &nodes[3], &right_id, false, 30).await;
  wait_local_group_presence(&http, &nodes[3], &right2_id, false, 30).await;

  let page: Value = http
    .get(nodes[0].url("/rocksdb/entries?group_id=users&prefix=k"))
    .send()
    .await
    .unwrap()
    .sonic_json()
    .await
    .unwrap();
  let audit = page["migration_segments"]
    .as_array()
    .unwrap()
    .iter()
    .find(|segment| segment["migration_id"].as_str() == Some(&migration_id))
    .unwrap();
  assert_eq!(audit["state"], "deleted");
  assert_eq!(audit["verification"], frozen_verification.unwrap());

  for via in [0, 3, 4] {
    for (k, v) in &expected {
      let read = read_kv(&http, &nodes[via], "users", k).await;
      assert_eq!(
        read["value"].as_str(),
        Some(v.as_str()),
        "post-restart key {k} via {via}"
      );
    }
  }
  assert_eq!(
    read_kv(&http, &nodes[4], "orders", "o-a").await["value"],
    "order-a"
  );
  assert_eq!(cli_list_prefix(&nodes[4], "users", "k").await, expected);
  write_kv(&http, &nodes[5], "users", "k00", "updated-after-restart").await;
  assert_eq!(
    read_kv(&http, &nodes[2], "users", "k00").await["value"],
    "updated-after-restart"
  );
}

#[tokio::test]
async fn migration_operation_query_and_retry_survive_control_restart() {
  let extra = vec![
    "--disable-shard-auto-balance".into(),
    "--shard-split-keys".into(),
    "0".into(),
  ];
  let (mut cluster, layout_path, _) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("users", &[0, 1, 2]),
      ("orders", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let http = client();
  for position in 0 .. 20 {
    write_kv(
      &http,
      &cluster[0],
      "users",
      &format!("k{position:03}"),
      "retained",
    )
    .await;
  }
  let key = "recoverable-split";
  let body =
    json!({"group_id":"users", "key":"k010", "target_replicas":ids(&cluster[3..]), "wait":false});
  let timestamp = now_unix_ms() / 1000;
  let request = http
    .post(cluster[0].url("/shards/split"))
    .header("Idempotency-Key", key)
    .header("X-Operation-Timestamp", timestamp.to_string())
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(&body).unwrap());
  let submitted = request.try_clone().unwrap().send().await.unwrap();
  let submitted_status = submitted.status();
  let submitted: Value = submitted.sonic_json().await.unwrap();
  assert!(
    submitted_status.is_success(),
    "{submitted_status}: {submitted}"
  );
  let migration_id = submitted["migration_id"].as_str().unwrap();
  let query_path = format!("/shards/operations/{key}");
  let status: Value = http
    .get(cluster[4].url(&query_path))
    .send()
    .await
    .unwrap()
    .sonic_json()
    .await
    .unwrap();
  assert_eq!(status["migration_id"], migration_id);
  assert!(
    [
      "queued",
      "running",
      "pending_cleanup",
      "completed",
      "failed"
    ]
    .contains(&status["status"].as_str().unwrap())
  );
  wait_migrations_quiet(&http, &cluster, 60).await;
  for node in cluster.iter_mut() {
    node.stop();
  }
  for node in cluster.iter_mut() {
    node.start(&layout_path, &extra);
  }
  wait_topology(
    &http,
    &cluster,
    "completed operation restored",
    60,
    |topology| {
      topology["cleanup_history"]
        .as_array()
        .is_some_and(|records| {
          records
            .iter()
            .any(|record| record["migration"]["id"] == migration_id)
        })
    },
  )
  .await;
  let recovered = http.get(cluster[2].url(&query_path)).send().await.unwrap();
  assert_eq!(recovered.status(), reqwest::StatusCode::OK);
  let recovered: Value = recovered.sonic_json().await.unwrap();
  assert_eq!(recovered["status"], "completed");
  assert_eq!(recovered["migration_id"], migration_id);
  assert_eq!(recovered["operation_id"], status["operation_id"]);
  let retried = request.send().await.unwrap();
  assert!(retried.status().is_success());
  let retried: Value = retried.sonic_json().await.unwrap();
  assert_eq!(retried["migration_id"], migration_id);
  let unknown = http
    .get(cluster[0].url("/shards/operations/not-retained"))
    .send()
    .await
    .unwrap();
  assert_eq!(unknown.status(), reqwest::StatusCode::NOT_FOUND);
  assert_eq!(
    read_kv(&http, &cluster[5], "users", "k019").await["value"],
    "retained"
  );
}

#[tokio::test]
async fn split_completes_when_tasks_and_source_leaders_fail() {
  let extra = vec!["--disable-shard-auto-balance".to_string()];
  let (mut cluster, layout_path, _) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("users", &[0, 1, 2]),
      ("orders", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let nodes = &mut cluster.nodes;

  let http = client();
  let mut expected = BTreeMap::new();
  for i in 0 .. 300 {
    let key = format!("k{i:03}");
    let value = format!("value-{i:03}-{}", "x".repeat(80));
    write_kv(&http, &nodes[3], "orders", &key, &value).await;
    expected.insert(key, value);
  }

  read_kv(&http, &nodes[0], "tasks", "__test_readiness").await;
  let tasks_leader_str = wait_group_leader(&http, nodes, "tasks", 30).await;
  let orders_leader_str = wait_group_leader(&http, nodes, "orders", 30).await;
  let tasks_leader_idx = nodes
    .iter()
    .position(|n| n.id.as_str() == tasks_leader_str)
    .unwrap();
  let orders_leader_idx = nodes
    .iter()
    .position(|n| n.id.as_str() == orders_leader_str)
    .unwrap();
  assert_ne!(tasks_leader_idx, orders_leader_idx);

  // Target replicas must keep a full quorum on surviving nodes so orders-s1 can elect
  // a leader while both old leaders are down.
  let survivors: Vec<usize> = (0 .. 6)
    .filter(|i| *i != tasks_leader_idx && *i != orders_leader_idx)
    .collect();
  let target_replicas: Vec<NodeId> = survivors[.. 3]
    .iter()
    .map(|&i| nodes[i].id.clone())
    .collect();
  let write_node_idx = survivors[3];

  let post_node = (0 .. 6).find(|i| *i != tasks_leader_idx).unwrap();
  let body = post_until_ok(
    &http,
    &nodes[post_node].url("/shards/split"),
    &json!({
      "group_id": "orders",
      "key": "k150",
      "target_replicas": target_replicas,
      "wait": false,
    }),
  )
  .await;
  let target_group = body["target_group"].as_str().unwrap().to_string();

  // Ensure migration CAS is committed in tasks before killing leaders.
  wait_topology(&http, nodes, "split migration enqueued", 15, |t| {
    t["migrations"].as_array().is_some_and(|m| !m.is_empty())
  })
  .await;

  nodes[tasks_leader_idx].stop();
  tokio::time::sleep(Duration::from_millis(150)).await;
  nodes[orders_leader_idx].stop();

  // Unfenced left half must remain writable while migration proceeds under new leaders.
  write_kv(
    &http,
    &nodes[write_node_idx],
    "orders",
    "k001-during",
    "during-split",
  )
  .await;
  expected.insert("k001-during".to_string(), "during-split".to_string());

  let post = wait_topology(
    &http,
    &nodes,
    "split completed despite leader failures",
    90,
    |t| {
      t["groups"].get(&target_group).is_some()
        && t["migrations"].as_array().is_some_and(|m| m.is_empty())
        && t["groups"]["orders"]["end"] == "k150"
    },
  )
  .await;
  assert!(post["groups"][&target_group]["replicas"].is_object());

  for i in [tasks_leader_idx, orders_leader_idx] {
    nodes[i].start(&layout_path, &extra);
  }

  for via in [1, 3, 5] {
    for (k, v) in &expected {
      let read = read_kv(&http, &nodes[via], "orders", k).await;
      assert_eq!(
        read["value"].as_str(),
        Some(v.as_str()),
        "key {k} via {via}"
      );
    }
  }
  write_kv(&http, &nodes[4], "orders", "k299-new", "right-tail").await;
  expected.insert("k299-new".to_string(), "right-tail".to_string());
  assert_eq!(cli_list_prefix(&nodes[0], "orders", "k").await, expected);
}

async fn wait_migrations_quiet(http: &reqwest::Client, nodes: &[Node], timeout_secs: u64) {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
  let mut quiet_since: Option<tokio::time::Instant> = None;
  loop {
    let mut idle_all = true;
    for node in nodes {
      if let Some(topo) = fetch_topology(http, node).await {
        let idle = topo["migrations"].as_array().is_some_and(|m| m.is_empty())
          && topo["last_migration_unix_ms"]
            .as_u64()
            .is_some_and(|last| now_unix_ms().saturating_sub(last) >= 2500);
        if !idle {
          idle_all = false;
          break;
        }
      } else {
        idle_all = false;
        break;
      }
    }
    if idle_all {
      quiet_since.get_or_insert_with(tokio::time::Instant::now);
      if quiet_since.unwrap().elapsed() >= Duration::from_secs(5) {
        return;
      }
    } else {
      quiet_since = None;
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "auto migrations did not converge within deadline"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
  }
}

#[tokio::test]
async fn gossip_discovers_unassigned_nodes_and_repairs_failed_replicas() {
  let extra = vec![
    "--shard-split-keys".into(),
    "4".into(),
    "--shard-max-groups-per-collection".into(),
    "2".into(),
    "--shard-migration-cooldown-ms".into(),
    "200".into(),
    "--shard-node-stability-ms".into(),
    "2000".into(),
    "--shard-failure-grace-ms".into(),
    "2000".into(),
  ];
  let (mut cluster, layout_path, _) =
    spawn_cluster(&[("tasks", &[0, 1, 2]), ("users", &[0, 1, 2])], &extra).await;
  let http = client();
  write_kv(
    &http,
    &cluster[0],
    "users",
    "before-expansion",
    "durable-value",
  )
  .await;
  wait_topology(
    &http,
    &cluster,
    "all shard nodes admitted",
    90,
    |topology| {
      topology["placement_nodes"]
        .as_array()
        .is_some_and(|nodes| nodes.len() == 6)
    },
  )
  .await;
  for index in 0 .. 12 {
    write_kv(
      &http,
      &cluster[0],
      "users",
      &format!("key-{index:02}"),
      "value",
    )
    .await;
  }
  let new_nodes: BTreeSet<_> = cluster[3 ..]
    .iter()
    .map(|node| node.id.to_string())
    .collect();
  let topology = wait_topology(
    &http,
    &cluster,
    "unassigned nodes discovered and assigned",
    90,
    |topology| {
      topology["groups"].as_object().is_some_and(|groups| {
        groups.iter().any(|(_, group)| {
          group["collection"] == "users"
            && group["replicas"]
              .as_object()
              .is_some_and(|replicas| replicas.iter().any(|(node, _)| new_nodes.contains(node)))
        })
      })
    },
  )
  .await;
  assert_eq!(topology["placement_nodes"].as_array().unwrap().len(), 6);
  wait_migrations_quiet(&http, &cluster, 90).await;
  let topology = wait_topology(&http, &cluster, "settled topology", 10, |topology| {
    topology["migrations"]
      .as_array()
      .is_some_and(|values| values.is_empty())
  })
  .await;
  let (group_id, group) = topology["groups"]
    .as_object()
    .unwrap()
    .iter()
    .find(|(_, group)| {
      group["collection"] == "users"
        && group["replicas"]
          .as_object()
          .is_some_and(|replicas| replicas.iter().any(|(node, _)| new_nodes.contains(node)))
    })
    .unwrap();
  let group_id = group_id.to_owned();
  let replicas = group["replicas"].as_object().unwrap();
  let failed_index = cluster
    .iter()
    .enumerate()
    .find(|(_, node)| {
      replicas.contains_key(&node.id.as_str()) && new_nodes.contains(node.id.as_str())
    })
    .map(|(index, _)| index)
    .unwrap();
  let failed_id = cluster[failed_index].id.to_string();
  cluster[failed_index].stop();
  let repaired = wait_topology(&http, &cluster, "failed replica replaced", 90, |topology| {
    topology["groups"][&group_id]["replicas"]
      .as_object()
      .is_some_and(|replicas| replicas.len() == 3 && !replicas.contains_key(&failed_id))
  })
  .await;
  assert_eq!(
    repaired["groups"]["tasks"]["replicas"]
      .as_object()
      .unwrap()
      .len(),
    3
  );
  assert_eq!(
    read_kv(&http, &cluster[0], "users", "before-expansion").await["value"],
    "durable-value"
  );
  cluster[failed_index].start(&layout_path, &extra);
  assert!(
    cluster[failed_index]
      .directory
      .join("db/discovery/CURRENT")
      .exists()
  );
  assert_eq!(
    read_kv(&http, &cluster[failed_index], "users", "before-expansion").await["value"],
    "durable-value"
  );
}

#[tokio::test]
async fn auto_balance_moves_overloaded_replicas_and_preserves_data() {
  let extra = vec!["--shard-split-keys".to_string(), "0".to_string()];
  let (cluster, _, layout) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("c1", &[0, 1, 2]),
      ("c2", &[0, 1, 2]),
      ("c3", &[0, 1, 2]),
      ("c4", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let nodes = &cluster.nodes;

  let http = client();
  let mut c1_expected = BTreeMap::new();
  for i in 0 .. 20 {
    let key = format!("k{i:02}");
    write_kv(&http, &nodes[0], "c1", &key, &format!("val-{i}")).await;
    c1_expected.insert(key, format!("val-{i}"));
  }
  let mut c2_expected = BTreeMap::new();
  for i in 0 .. 5 {
    let key = format!("c2-key-{i}");
    write_kv(&http, &nodes[1], "c2", &key, &format!("c2-val-{i}")).await;
    c2_expected.insert(key, format!("c2-val-{i}"));
  }
  let mut c4_expected = BTreeMap::new();
  for i in 0 .. 5 {
    let key = format!("c4-key-{i}");
    write_kv(&http, &nodes[5], "c4", &key, &format!("c4-val-{i}")).await;
    c4_expected.insert(key, format!("c4-val-{i}"));
  }

  let initial_static: BTreeMap<String, BTreeSet<String>> = layout
    .groups
    .iter()
    .map(|(g, m)| {
      (
        g.clone(),
        m.keys().map(|n| n.as_str().to_string()).collect(),
      )
    })
    .collect();

  // Nodes {0,1,2} hold 3 non-tasks shards each while {3,4,5} hold only c4, so auto-balance
  // moves replicas from {0,1,2} onto {3,4,5}. Auto-split is disabled (--shard-split-keys 0),
  // so every group stays a single range and its replica set is a pure Move witness.
  wait_topology(&http, &nodes, "auto-balance move committed", 90, |t| {
    ["c1", "c2", "c3", "c4"].iter().any(|g| {
      let Some(group) = t["groups"].get(*g) else {
        return false;
      };
      let replicas: BTreeSet<String> = group["replicas"]
        .as_object()
        .into_iter()
        .flat_map(|members| members.iter().map(|(node, _)| node.to_owned()))
        .collect();
      replicas != initial_static[*g]
    })
  })
  .await;

  wait_migrations_quiet(&http, &nodes, 120).await;

  for via in [0, 3, 4] {
    for (k, v) in &c1_expected {
      let read = read_kv(&http, &nodes[via], "c1", k).await;
      assert_eq!(
        read["value"].as_str(),
        Some(v.as_str()),
        "c1 key {k} via {via}"
      );
    }
    for (k, v) in &c2_expected {
      assert_eq!(
        read_kv(&http, &nodes[via], "c2", k).await["value"].as_str(),
        Some(v.as_str())
      );
    }
    for (k, v) in &c4_expected {
      assert_eq!(
        read_kv(&http, &nodes[via], "c4", k).await["value"].as_str(),
        Some(v.as_str())
      );
    }
  }

  assert_eq!(cli_list_prefix(&nodes[0], "c1", "k").await, c1_expected);
  assert_eq!(cli_list_prefix(&nodes[4], "c1", "k").await, c1_expected);

  write_kv(&http, &nodes[4], "c1", "k00", "post-balance-update").await;
  assert_eq!(
    read_kv(&http, &nodes[2], "c1", "k00").await["value"],
    "post-balance-update"
  );
}

#[tokio::test]
async fn online_split_preserves_concurrent_updates_deletes_and_empty_key() {
  let extra = vec![
    "--disable-shard-auto-balance".into(),
    "--shard-split-keys".into(),
    "0".into(),
  ];
  let (cluster, _, _) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("users", &[0, 1, 2]),
      ("orders", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let http = client();
  write_kv(&http, &cluster[5], "users", "", "empty-value").await;
  for index in 0 .. 160 {
    write_kv(
      &http,
      &cluster[5],
      "users",
      &format!("k{index:03}"),
      &"v".repeat(16 * 1024),
    )
    .await;
  }
  let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
  let writer_stop = stop.clone();
  let writer_http = http.clone();
  let write_url = cluster[4].url("/write");
  let delete_url = cluster[4].url("/delete");
  let (started_tx, started_rx) = tokio::sync::oneshot::channel();
  let writer = tokio::spawn(async move {
    let mut iteration = 0usize;
    let mut started_tx = Some(started_tx);
    while iteration < 20 || !writer_stop.load(std::sync::atomic::Ordering::SeqCst) {
      let value = format!("concurrent-{iteration}");
      post_until_ok(
        &writer_http,
        &write_url,
        &json!({"group_id":"users", "key":"k150", "value":value}),
      )
      .await;
      post_until_ok(
        &writer_http,
        &delete_url,
        &json!({"group_id":"users", "key":"k151"}),
      )
      .await;
      post_until_ok(
        &writer_http,
        &write_url,
        &json!({"group_id":"users", "key":"z-new", "value":value}),
      )
      .await;
      if let Some(started_tx) = started_tx.take() {
        let _ = started_tx.send(());
      }
      iteration += 1;
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
    format!("concurrent-{}", iteration - 1)
  });
  started_rx.await.unwrap();
  let response = migration_post(&http, cluster[5].url("/shards/split"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(
      sonic_rs::to_vec(&json!({
        "group_id":"users", "key":"", "target_replicas":ids(&cluster[3..6]),
        "wait":true, "wait_timeout_ms":60000,
      }))
      .unwrap(),
    )
    .send()
    .await
    .unwrap();
  let status = response.status();
  let body: Value = response.sonic_json().await.unwrap();
  stop.store(true, std::sync::atomic::Ordering::SeqCst);
  let last_value = writer.await.unwrap();
  assert_eq!(status, reqwest::StatusCode::OK, "{body}");
  assert_eq!(body["completed"], true, "{body}");
  let target = body["target_group"].as_str().unwrap();
  for via in [0, 4, 5] {
    assert_eq!(
      read_kv(&http, &cluster[via], "users", "").await["value"],
      "empty-value"
    );
    assert_eq!(
      read_kv(&http, &cluster[via], "users", "k150").await["value"],
      last_value
    );
    assert!(read_kv(&http, &cluster[via], "users", "k151").await["value"].is_null());
    assert_eq!(
      read_kv(&http, &cluster[via], "users", "z-new").await["value"],
      last_value
    );
  }
  let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
  loop {
    let source_keys = physical_keys(&http, &cluster[0], "users", "").await;
    let keys = physical_keys(&http, &cluster[3], target, "").await;
    if source_keys.is_empty() && keys.len() == 161 && keys.contains("") && !keys.contains("k151") {
      break;
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "replicas did not apply cleanup and import: {source_keys:?} {keys:?}"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
}

#[tokio::test]
async fn auto_split_by_bytes_preserves_data_and_exposes_capacity() {
  check_byte_auto_split(None).await;
}

#[tokio::test]
async fn auto_split_respects_explicit_collection_limit() {
  check_byte_auto_split(Some(2)).await;
}

async fn check_byte_auto_split(limit: Option<usize>) {
  let mut extra = vec![
    "--shard-split-keys".into(),
    "0".into(),
    "--shard-split-bytes".into(),
    "1024".into(),
    "--shard-migration-cooldown-ms".into(),
    "300".into(),
    "--disable-shard-auto-balance".into(),
  ];
  if let Some(limit) = limit {
    extra.extend([
      "--shard-max-groups-per-collection".into(),
      limit.to_string(),
    ]);
  }
  let (cluster, _, _) =
    spawn_cluster(&[("tasks", &[0, 1, 2]), ("users", &[0, 1, 2])], &extra).await;
  let http = client();
  let payload = "中".repeat(100);
  for index in 0 .. 8 {
    write_kv(&http, &cluster[0], "users", &format!("k{index}"), &payload).await;
  }
  wait_topology(
    &http,
    &cluster,
    "byte threshold created groups",
    90,
    |topology| {
      topo_groups(topology)
        .into_iter()
        .filter(|group| group["collection"] == "users")
        .count()
        >= limit.unwrap_or(3)
    },
  )
  .await;
  wait_migrations_quiet(&http, &cluster, 120).await;
  for index in 0 .. 8 {
    assert_eq!(
      read_kv(&http, &cluster[4], "users", &format!("k{index}")).await["value"],
      payload
    );
  }
  let snapshot: openraft_libp2p_cluster::kubernetes::CapacitySnapshot = http
    .get(cluster[0].url("/shards/capacity"))
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap()
    .sonic_json()
    .await
    .unwrap();
  let shards: Vec<_> = snapshot
    .groups
    .iter()
    .filter(|group| group.group_id != "tasks")
    .collect();
  assert!(shards.len() >= limit.unwrap_or(3));
  assert_eq!(shards.iter().map(|group| group.bytes).sum::<u64>(), 8 * 302);
  assert!(shards.iter().all(|group| group.replicas == 3));
  if let Some(limit) = limit {
    assert_eq!(shards.len(), limit);
    assert!(shards.iter().any(|group| group.bytes >= 1024));
  } else {
    assert!(shards.iter().all(|group| group.bytes < 1024));
  }
}

#[tokio::test]
async fn auto_split_converges_and_preserves_data() {
  let extra = vec![
    "--shard-split-keys".to_string(),
    "12".to_string(),
    "--shard-max-groups-per-collection".to_string(),
    "8".to_string(),
    "--shard-migration-cooldown-ms".to_string(),
    "300".to_string(),
    "--disable-shard-auto-balance".to_string(),
  ];
  let (cluster, _, layout) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("c1", &[0, 1, 2]),
      ("c2", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let _ = layout;
  let nodes = &cluster.nodes;

  let http = client();
  let mut c1_expected = BTreeMap::new();
  for i in 0 .. 60 {
    let key = format!("k{i:02}");
    write_kv(&http, &nodes[0], "c1", &key, &format!("val-{i}")).await;
    c1_expected.insert(key, format!("val-{i}"));
  }
  let mut c2_expected = BTreeMap::new();
  for i in 0 .. 5 {
    let key = format!("c2-key-{i}");
    write_kv(&http, &nodes[4], "c2", &key, &format!("c2-val-{i}")).await;
    c2_expected.insert(key, format!("c2-val-{i}"));
  }

  wait_topology(&http, &nodes, "auto-split created shards", 90, |t| {
    topo_groups(t)
      .into_iter()
      .filter(|g| g["collection"] == "c1")
      .count()
      >= 4
  })
  .await;

  // Let auto-split reach its natural fixed point, then confirm it stays quiet.
  wait_migrations_quiet(&http, &nodes, 120).await;

  for via in [0, 3, 4] {
    for (k, v) in &c1_expected {
      let read = read_kv(&http, &nodes[via], "c1", k).await;
      assert_eq!(
        read["value"].as_str(),
        Some(v.as_str()),
        "c1 key {k} via {via}"
      );
    }
    for (k, v) in &c2_expected {
      assert_eq!(
        read_kv(&http, &nodes[via], "c2", k).await["value"].as_str(),
        Some(v.as_str())
      );
    }
  }

  assert_eq!(cli_list_prefix(&nodes[0], "c1", "k").await, c1_expected);
  assert_eq!(cli_list_prefix(&nodes[4], "c1", "k").await, c1_expected);

  write_kv(&http, &nodes[4], "c1", "k00", "post-auto-update").await;
  assert_eq!(
    read_kv(&http, &nodes[2], "c1", "k00").await["value"],
    "post-auto-update"
  );
}

async fn merge_and_wait(http: &reqwest::Client, node: &Node, source: &str, target: &str) -> Value {
  let response = migration_post(http, node.url("/shards/merge"))
    .header(reqwest::header::CONTENT_TYPE, "application/json").body(sonic_rs::to_vec(&json!({"source_group":source, "target_group":target, "wait":true, "wait_timeout_ms":60000}),).unwrap())
    .send()
    .await
    .unwrap();
  let status = response.status();
  let body: Value = response.sonic_json().await.unwrap();
  assert_eq!(status, reqwest::StatusCode::OK, "{body}");
  assert_eq!(body["completed"], true, "{body}");
  body
}

#[tokio::test]
async fn merge_shrinks_groups_preserves_live_crud_and_survives_restart() {
  let extra = vec![
    "--disable-shard-auto-balance".into(),
    "--shard-split-keys".into(),
    "0".into(),
  ];
  let (mut cluster, layout_path, _) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("users", &[0, 1, 2]),
      ("orders", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let http = client();
  let mut expected = BTreeMap::new();
  expected.insert(String::new(), "empty-value".into());
  for index in 0 .. 120 {
    expected.insert(
      format!("k{index:03}"),
      format!("initial-{index}-{}", "x".repeat(16 * 1024)),
    );
  }
  for (key, value) in &expected {
    write_kv(&http, &cluster[5], "users", key, value).await;
  }
  let split = post_until_ok(
    &http,
    &cluster[4].url("/shards/split"),
    &json!({
      "group_id":"users", "key":"k060", "target_replicas":ids(&cluster[3..6]),
      "wait":true, "wait_timeout_ms":60000,
    }),
  )
  .await;
  let middle = split["target_group"].as_str().unwrap().to_string();
  let split = post_until_ok(&http, &cluster[4].url("/shards/split"), &json!({
    "group_id":middle, "key":"k090", "target_replicas":[cluster[1].id, cluster[2].id, cluster[4].id],
    "wait":true, "wait_timeout_ms":60000,
  })).await;
  let right = split["target_group"].as_str().unwrap().to_string();
  wait_topology(&http, &cluster, "split cleanup finished", 30, |topology| {
    topology["pending_cleanup"]
      .as_array()
      .is_some_and(|values| values.is_empty())
      && topology["migrations"]
        .as_array()
        .is_some_and(|values| values.is_empty())
  })
  .await;
  for (source, target) in [
    ("tasks", "users"),
    ("users", "orders"),
    ("users", right.as_str()),
    ("users", "users"),
  ] {
    let response = migration_post(&http, cluster[4].url("/shards/merge"))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(sonic_rs::to_vec(&json!({"source_group":source,"target_group":target})).unwrap())
      .send()
      .await
      .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::BAD_REQUEST);
  }
  let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
  let writer_stop = stop.clone();
  let writer_http = http.clone();
  let write_url = cluster[5].url("/write");
  let delete_url = cluster[5].url("/delete");
  let (started_tx, started_rx) = tokio::sync::oneshot::channel();
  let writer = tokio::spawn(async move {
    let mut iteration = 0;
    let mut started = Some(started_tx);
    while iteration < 12 || !writer_stop.load(std::sync::atomic::Ordering::SeqCst) {
      for key in ["k075", "k080-new", "k010", "k100"] {
        post_until_ok(
          &writer_http,
          &write_url,
          &json!({"group_id":"users", "key":key, "value":format!("live-{iteration}")}),
        )
        .await;
      }
      post_until_ok(
        &writer_http,
        &delete_url,
        &json!({"group_id":"users", "key":"k076"}),
      )
      .await;
      if let Some(sender) = started.take() {
        let _ = sender.send(());
      }
      iteration += 1;
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
    format!("live-{}", iteration - 1)
  });
  started_rx.await.unwrap();
  let merged = merge_and_wait(&http, &cluster[4], &middle, "users").await;
  let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
  loop {
    let page: Value = http
      .get(cluster[0].url("/rocksdb/entries?group_id=users&prefix=k"))
      .send()
      .await
      .unwrap()
      .sonic_json()
      .await
      .unwrap();
    let segments = page["migration_segments"].as_array().unwrap();
    if let Some(audit) = segments.iter().find(|segment| {
      segment["migration_id"] == merged["migration_id"] && segment["state"] == "completed"
    }) {
      assert!(segments.len() >= 2);
      assert_eq!(audit["role"], "target");
      assert_eq!(audit["start"], "k060");
      assert_eq!(audit["end"], "k090");
      assert_eq!(audit["verification"]["rows"], 30);
      break;
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "merge audit: {page}"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
  stop.store(true, std::sync::atomic::Ordering::SeqCst);
  let final_value = writer.await.unwrap();
  for key in ["k075", "k080-new", "k010", "k100"] {
    expected.insert(key.into(), final_value.clone());
  }
  expected.remove("k076");
  assert_eq!(cli_list_prefix(&cluster[5], "users", "").await, expected);
  let topology = fetch_topology(&http, &cluster[0]).await.unwrap();
  assert_eq!(topology["groups"]["users"]["end"], "k090");
  assert!(topology["groups"].get(&middle).is_none());
  for node in &cluster[3 .. 6] {
    wait_local_group_presence(&http, node, &middle, false, 30).await;
  }

  merge_and_wait(&http, &cluster[5], "users", &right).await;
  for node in &cluster[.. 3] {
    wait_local_group_presence(&http, node, "users", false, 30).await;
  }
  let topology = fetch_topology(&http, &cluster[5]).await.unwrap();
  assert_eq!(
    topology["groups"]
      .as_object()
      .unwrap()
      .iter()
      .map(|(_, value)| value)
      .filter(|group| group["collection"] == "users")
      .count(),
    1
  );
  assert_eq!(cli_list_prefix(&cluster[0], "users", "").await, expected);
  for node in cluster.iter_mut() {
    node.stop();
  }
  for node in cluster.iter_mut() {
    node.start(&layout_path, &extra);
  }
  wait_topology(
    &http,
    &cluster,
    "merged topology recovered",
    60,
    |topology| {
      topology["groups"].get("users").is_none()
        && topology["groups"][&right]["start"].is_null()
        && topology["groups"][&right]["end"].is_null()
        && topology["retired_groups"]
          .as_array()
          .is_some_and(|groups| groups.iter().any(|group| group == "users"))
    },
  )
  .await;
  assert_eq!(cli_list_prefix(&cluster[0], "users", "").await, expected);
  write_kv(&http, &cluster[0], "users", "", "after-restart").await;
  expected.insert(String::new(), "after-restart".into());
  let split = post_until_ok(
    &http,
    &cluster[0].url("/shards/split"),
    &json!({
      "group_id":right, "key":"k080", "target_replicas":ids(&cluster[..3]),
      "wait":true,"wait_timeout_ms":60000,
    }),
  )
  .await;
  let new_group = split["target_group"].as_str().unwrap();
  assert_ne!(new_group, middle);
  merge_and_wait(&http, &cluster[0], new_group, &right).await;
  assert_eq!(cli_list_prefix(&cluster[5], "users", "").await, expected);
}

#[tokio::test]
async fn merge_recovers_when_control_and_source_leaders_fail() {
  let extra = vec![
    "--disable-shard-auto-balance".into(),
    "--shard-split-keys".into(),
    "0".into(),
  ];
  let (mut cluster, layout_path, _) =
    spawn_cluster(&[("tasks", &[0, 1, 2]), ("users", &[3, 4, 5])], &extra).await;
  let http = client();
  for index in 0 .. 100 {
    write_kv(
      &http,
      &cluster[0],
      "users",
      &format!("k{index:03}"),
      &format!("value-{index}"),
    )
    .await;
  }
  let split = post_until_ok(&http, &cluster[0].url("/shards/split"), &json!({
    "group_id":"users","key":"k050","target_replicas":ids(&cluster[..3]),"wait":true,"wait_timeout_ms":60000,
  })).await;
  let target = split["target_group"].as_str().unwrap().to_string();
  wait_topology(&http, &cluster, "split idle", 30, |topology| {
    topology["pending_cleanup"]
      .as_array()
      .is_some_and(|values| values.is_empty())
  })
  .await;
  let control_leader = wait_group_leader(&http, &cluster, "tasks", 30).await;
  let source_leader = wait_group_leader(&http, &cluster, "users", 30).await;
  let control_index = cluster
    .iter()
    .position(|node| node.id.as_str() == control_leader)
    .unwrap();
  let source_index = cluster
    .iter()
    .position(|node| node.id.as_str() == source_leader)
    .unwrap();
  cluster[source_index].stop();
  let posted = post_until_ok(
    &http,
    &cluster[control_index].url("/shards/merge"),
    &json!({
      "source_group":"users","target_group":target,
    }),
  )
  .await;
  assert!(posted["migration_id"].is_str());
  cluster[control_index].stop();
  wait_topology(
    &http,
    &cluster,
    "merge resumed after leader failures",
    90,
    |topology| {
      topology["groups"].get("users").is_none()
        && topology["migrations"]
          .as_array()
          .is_some_and(|values| values.is_empty())
        && topology["pending_cleanup"]
          .as_array()
          .is_some_and(|values| values.is_empty())
    },
  )
  .await;
  for index in [source_index, control_index] {
    cluster[index].start(&layout_path, &extra);
  }
  for index in 0 .. 100 {
    assert_eq!(
      read_kv(&http, &cluster[0], "users", &format!("k{index:03}")).await["value"],
      format!("value-{index}")
    );
  }
}

#[tokio::test]
async fn unavailable_groups_time_out_without_reporting_missing_data() {
  let extra = vec![
    "--disable-shard-auto-balance".into(),
    "--shard-split-keys".into(),
    "0".into(),
  ];
  let (mut cluster, layout_path, _) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("users", &[3, 4, 5]),
      ("orders", &[0, 1, 2]),
    ],
    &extra,
  )
  .await;
  let http = client();
  write_kv(&http, &cluster[0], "users", "durable", "kept").await;
  let missing = read_kv(&http, &cluster[0], "users", "absent").await;
  assert_eq!(missing["ok"], true);
  assert_eq!(missing["found"], false);
  assert_eq!(missing["code"], "NOT_FOUND");
  let started = tokio::time::Instant::now();
  let unknown = http
    .post(cluster[0].url("/read"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(&json!({"group_id":"missing-group", "key":"durable"})).unwrap())
    .send()
    .await
    .unwrap();
  assert_eq!(unknown.status(), reqwest::StatusCode::NOT_FOUND);
  assert_eq!(
    unknown.sonic_json::<Value>().await.unwrap()["code"],
    "GROUP_NOT_FOUND"
  );
  assert!(started.elapsed() < Duration::from_secs(2));
  for index in [0, 3] {
    let current: Value = http
      .get(cluster[index].url("/config"))
      .send()
      .await
      .unwrap()
      .sonic_json()
      .await
      .unwrap();
    post_until_ok(
      &http,
      &cluster[index].url("/config"),
      &json!({"expected_version":current["config"]["version"], "kv_request_timeout_ms":750}),
    )
    .await;
  }
  cluster[4].stop();
  cluster[5].stop();
  for gateway in [0, 3] {
    let started = tokio::time::Instant::now();
    let response = http
      .post(cluster[gateway].url("/read"))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(sonic_rs::to_vec(&json!({"group_id":"users", "key":"durable"})).unwrap())
      .send()
      .await
      .unwrap();
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(matches!(
      response.status(),
      reqwest::StatusCode::GATEWAY_TIMEOUT | reqwest::StatusCode::SERVICE_UNAVAILABLE
    ));
    let body: Value = response.sonic_json().await.unwrap();
    assert_eq!(body["ok"], false);
    assert_eq!(body["found"], false);
    assert_eq!(body["retryable"], true);
    assert_ne!(body["code"], "NOT_FOUND");
  }
  cluster[3].stop();
  let started = tokio::time::Instant::now();
  let response = http
    .post(cluster[0].url("/read"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(&json!({"group_id":"users", "key":"durable"})).unwrap())
    .send()
    .await
    .unwrap();
  assert!(started.elapsed() < Duration::from_secs(3));
  assert!(
    !response.sonic_json::<Value>().await.unwrap()["ok"]
      .as_bool()
      .unwrap()
  );
  write_kv(&http, &cluster[1], "orders", "healthy", "available").await;
  assert_eq!(
    read_kv(&http, &cluster[2], "orders", "healthy").await["value"],
    "available"
  );
  for node in &mut cluster[3 .. 6] {
    node.start(&layout_path, &extra);
  }
  assert_eq!(
    read_kv(&http, &cluster[0], "users", "durable").await["value"],
    "kept"
  );
}

async fn set_parallel_policy(http: &reqwest::Client, nodes: &[Node], min_disk_free_bytes: u64) {
  let topology = wait_topology(http, nodes, "topology before policy update", 30, |_| true).await;
  let response = http.post(nodes[0].url("/shards/policy"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(&json!({
      "expected_version":topology["version"],
      "migration_policy":{"mode":"conflict_domains", "max_concurrent":2, "isolate_target_replicas":false},
      "scheduling_policy":{"min_disk_free_bytes":min_disk_free_bytes},
    })).unwrap())
    .send().await.unwrap();
  let status = response.status();
  let body: Value = response.sonic_json().await.unwrap();
  assert_eq!(status, reqwest::StatusCode::OK, "{body}");
  assert_eq!(body["applied"], true, "{body}");
}

async fn assert_migration_rejected(
  http: &reqwest::Client,
  node: &Node,
  path: &str,
  body: &Value,
  reason: &str,
) {
  let response = migration_post(http, node.url(path))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(body).unwrap())
    .send()
    .await
    .unwrap();
  let status = response.status();
  let body: Value = response.sonic_json().await.unwrap();
  assert!(
    status.is_client_error(),
    "expected rejection, got {status}: {body}"
  );
  assert!(
    body["error"]
      .as_str()
      .is_some_and(|error| error.contains(reason)),
    "{body}"
  );
}

#[tokio::test]
#[ignore = "starts six real nodes and stops migration peers to observe concurrent tasks"]
async fn different_collections_migrate_concurrently_and_manual_targets_enforce_disk_limits() {
  let extra = vec![
    "--disable-shard-auto-balance".into(),
    "--shard-split-keys".into(),
    "0".into(),
    "--shard-split-bytes".into(),
    "0".into(),
  ];
  let (mut cluster, layout_path, _) = spawn_cluster(
    &[
      ("tasks", &[0, 1, 2]),
      ("users", &[0, 1, 2]),
      ("orders", &[3, 4, 5]),
    ],
    &extra,
  )
  .await;
  let http = client();
  for collection in ["users", "orders"] {
    for (key, value) in [("a", "left-durable"), ("z", "right-durable")] {
      write_kv(&http, &cluster[0], collection, key, value).await;
    }
  }
  let original_users = ids(&cluster[.. 3]);
  let original_orders = ids(&cluster[3 ..]);
  let split = post_until_ok(
    &http,
    &cluster[0].url("/shards/split"),
    &json!({
      "group_id":"users", "key":"m", "target_replicas":original_users,
      "wait":true, "wait_timeout_ms":60000,
    }),
  )
  .await;
  assert_eq!(split["completed"], true, "{split}");
  let users_right = split["target_group"].as_str().unwrap().to_string();
  wait_topology(
    &http,
    &cluster,
    "initial split cleanup completed",
    30,
    |topology| {
      topology["migrations"]
        .as_array()
        .is_some_and(|tasks| tasks.is_empty())
        && topology["pending_cleanup"]
          .as_array()
          .is_some_and(|tasks| tasks.is_empty())
    },
  )
  .await;

  set_parallel_policy(&http, &cluster, u64::MAX).await;
  assert_migration_rejected(
    &http,
    &cluster[0],
    "/shards/move",
    &json!({
      "group_id":"users", "target_nodes":original_orders, "wait":false,
    }),
    "pressure rejected",
  )
  .await;
  assert_migration_rejected(
    &http,
    &cluster[0],
    "/shards/split",
    &json!({
      "group_id":"orders", "key":"m", "target_replicas":original_users, "wait":false,
    }),
    "pressure rejected",
  )
  .await;
  let unchanged = wait_topology(
    &http,
    &cluster,
    "disk rejection leaves topology idle",
    10,
    |topology| {
      topology["migrations"]
        .as_array()
        .is_some_and(|tasks| tasks.is_empty())
        && topology["pending_cleanup"]
          .as_array()
          .is_some_and(|tasks| tasks.is_empty())
    },
  )
  .await;
  assert_eq!(unchanged["groups"].as_object().unwrap().len(), 4);

  set_parallel_policy(&http, &cluster, 1).await;
  for node in &mut cluster[3 ..] {
    node.stop();
  }
  assert_migration_rejected(
    &http,
    &cluster[0],
    "/shards/move",
    &json!({
      "group_id":"users", "target_nodes":original_orders, "wait":false,
    }),
    "pressure unknown",
  )
  .await;
  assert_migration_rejected(
    &http,
    &cluster[0],
    "/shards/split",
    &json!({
      "group_id":"users", "key":"b", "target_replicas":original_orders, "wait":false,
    }),
    "pressure unknown",
  )
  .await;

  set_parallel_policy(&http, &cluster[.. 3], 0).await;
  let users_move = post_until_ok(
    &http,
    &cluster[0].url("/shards/move"),
    &json!({
      "group_id":"users", "target_nodes":original_orders, "wait":false,
    }),
  )
  .await;
  let users_migration = users_move["migration_id"].as_str().unwrap().to_string();
  wait_topology(
    &http,
    &cluster[.. 3],
    "first move blocked on stopped targets",
    10,
    |topology| {
      topology["migrations"]
        .as_array()
        .is_some_and(|tasks| tasks.len() == 1 && tasks[0]["id"] == users_migration)
    },
  )
  .await;
  assert_migration_rejected(&http, &cluster[0], "/shards/move", &json!({
    "group_id":"users", "target_nodes":[cluster[0].id, cluster[1].id, cluster[3].id], "wait":false,
  }), "migration conflicts with").await;
  assert_migration_rejected(
    &http,
    &cluster[0],
    "/shards/merge",
    &json!({
      "source_group":users_right, "target_group":"users", "wait":false,
    }),
    "migration conflicts with",
  )
  .await;
  let orders_move = post_until_ok(
    &http,
    &cluster[1].url("/shards/move"),
    &json!({
      "group_id":"orders", "target_nodes":original_users, "wait":false,
    }),
  )
  .await;
  let orders_migration = orders_move["migration_id"].as_str().unwrap().to_string();
  assert_ne!(users_migration, orders_migration);
  let concurrent = wait_topology(
    &http,
    &cluster[.. 3],
    "two different collections migrating together",
    10,
    |topology| {
      let tasks: Vec<_> = topology["migrations"]
        .as_array()
        .unwrap()
        .iter()
        .chain(topology["pending_cleanup"].as_array().unwrap())
        .collect();
      tasks.len() == 2
        && tasks
          .iter()
          .any(|task| task["id"] == users_migration && task["collection"] == "users")
        && tasks
          .iter()
          .any(|task| task["id"] == orders_migration && task["collection"] == "orders")
    },
  )
  .await;
  assert_eq!(
    concurrent["migration_policy"]["max_concurrent"].as_u64(),
    Some(2)
  );
  for node in &mut cluster[3 ..] {
    node.start(&layout_path, &extra);
  }
  let users_targets = id_set(
    &original_orders
      .iter()
      .map(ToString::to_string)
      .collect::<Vec<_>>(),
  );
  let orders_targets = id_set(
    &original_users
      .iter()
      .map(ToString::to_string)
      .collect::<Vec<_>>(),
  );
  wait_topology(
    &http,
    &cluster,
    "both moves committed and cleaned",
    120,
    |topology| {
      topology["migrations"]
        .as_array()
        .is_some_and(|tasks| tasks.is_empty())
        && topology["pending_cleanup"]
          .as_array()
          .is_some_and(|tasks| tasks.is_empty())
        && topology["groups"]["users"]["replicas"]
          .as_object()
          .is_some_and(|replicas| {
            replicas
              .iter()
              .map(|(node, _)| node.to_string())
              .collect::<BTreeSet<_>>()
              == users_targets
          })
        && topology["groups"]["orders"]["replicas"]
          .as_object()
          .is_some_and(|replicas| {
            replicas
              .iter()
              .map(|(node, _)| node.to_string())
              .collect::<BTreeSet<_>>()
              == orders_targets
          })
    },
  )
  .await;
  set_parallel_policy(&http, &cluster, 1).await;
  let orders_split = post_until_ok(
    &http,
    &cluster[0].url("/shards/split"),
    &json!({
      "group_id":"orders", "key":"m", "target_replicas":original_orders,
      "wait":true, "wait_timeout_ms":60000,
    }),
  )
  .await;
  assert_eq!(orders_split["completed"], true, "{orders_split}");
  for collection in ["users", "orders"] {
    for (key, value) in [("a", "left-durable"), ("z", "right-durable")] {
      for gateway in [0, 4] {
        assert_eq!(
          read_kv(&http, &cluster[gateway], collection, key).await["value"],
          value
        );
      }
    }
    write_kv(&http, &cluster[0], collection, "a-new", "left-after-move").await;
    write_kv(&http, &cluster[4], collection, "z-new", "right-after-move").await;
    assert_eq!(
      read_kv(&http, &cluster[4], collection, "a-new").await["value"],
      "left-after-move"
    );
    assert_eq!(
      read_kv(&http, &cluster[0], collection, "z-new").await["value"],
      "right-after-move"
    );
  }
}

fn now_unix_ms() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .unwrap()
    .as_millis() as u64
}
