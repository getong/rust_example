use std::{
  collections::BTreeMap,
  net::TcpListener,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  time::Duration,
};

use libp2p::{PeerId, identity};
use openraft::BasicNode;
use openraft_libp2p_cluster::{NodeId, http_client::JsonResponseExt, sharding::ShardLayout};
use sonic_rs::{JsonValueTrait, Value, json};

struct Node {
  id: NodeId,
  port: u16,
  http_port: u16,
  directory: PathBuf,
  child: Option<Child>,
}

impl Node {
  fn start(&mut self, layout: &Path) {
    let log = std::fs::OpenOptions::new()
      .create(true)
      .append(true)
      .open(self.directory.join("node.log"))
      .unwrap();
    self.child = Some(
      Command::new(env!("CARGO_BIN_EXE_openraft_libp2p_cluster"))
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

  fn url(&self, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", self.http_port)
  }
}

impl Drop for Node {
  fn drop(&mut self) {
    self.stop();
    if std::thread::panicking()
      && let Ok(log) = std::fs::read_to_string(self.directory.join("node.log"))
    {
      eprintln!("node {}:\n{log}", self.id);
    }
  }
}

async fn post_until_ok(client: &reqwest::Client, url: &str, body: &Value) -> Value {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
  loop {
    let response = match client
      .post(url)
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .body(sonic_rs::to_vec(body).unwrap())
      .send()
      .await
    {
      Ok(response) => response.sonic_json::<Value>().await.ok(),
      Err(_) => None,
    };
    if let Some(response) = &response
      && response["ok"] == true
    {
      return response.clone();
    }
    assert!(
      tokio::time::Instant::now() < deadline,
      "request to {url} did not succeed: {response:?}"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
  }
}

#[tokio::test]
async fn collections_replicate_only_to_owners_and_route_after_leader_failure() {
  let directory = tempfile::tempdir().unwrap();
  let mut reservations = Vec::new();
  let mut nodes = Vec::new();
  for index in 0 .. 6 {
    let listen = TcpListener::bind("127.0.0.1:0").unwrap();
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let key = identity::Keypair::generate_ed25519();
    let node_directory = directory.path().join(format!("node-{index}"));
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
      child: None,
    });
    reservations.push((listen, http));
  }
  let members = |slice: &[Node]| -> BTreeMap<NodeId, BasicNode> {
    slice
      .iter()
      .map(|node| {
        (
          node.id.clone(),
          BasicNode {
            addr: format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", node.port, node.id),
          },
        )
      })
      .collect()
  };
  let layout = ShardLayout {
    groups: BTreeMap::from([
      ("tasks".into(), members(&nodes[.. 3])),
      ("users".into(), members(&nodes[.. 3])),
      ("orders".into(), members(&nodes[3 ..])),
    ]),
  };
  layout.validate().unwrap();
  let layout_path = directory.path().join("layout.json");
  std::fs::write(&layout_path, sonic_rs::to_vec(&layout).unwrap()).unwrap();
  for (node, reservation) in nodes.iter_mut().zip(reservations) {
    drop(reservation);
    node.start(&layout_path);
  }
  let client = reqwest::Client::builder()
    .timeout(Duration::from_secs(15))
    .build()
    .unwrap();
  post_until_ok(
    &client,
    &nodes[3].url("/write"),
    &json!({"group_id":"users", "key":"same-key", "value":"Alice"}),
  )
  .await;
  post_until_ok(
    &client,
    &nodes[0].url("/write"),
    &json!({"group_id":"orders", "key":"same-key", "value":"order-1"}),
  )
  .await;
  let remote_address = format!("/ip4/127.0.0.1/tcp/{}/p2p/{}", nodes[0].port, nodes[0].id);
  let cli = tokio::task::spawn_blocking(move || {
    Command::new(env!("CARGO_BIN_EXE_olpc-kv"))
      .args([
        "--addr",
        &remote_address,
        "--group",
        "orders",
        "get",
        "same-key",
      ])
      .output()
      .unwrap()
  })
  .await
  .unwrap();
  assert!(
    cli.status.success(),
    "{}",
    String::from_utf8_lossy(&cli.stderr)
  );
  assert!(
    String::from_utf8_lossy(&cli.stdout).contains("found: true, value: order-1"),
    "{}",
    String::from_utf8_lossy(&cli.stdout)
  );
  post_until_ok(
    &client,
    &nodes[3].url("/read"),
    &json!({"group_id":"tasks", "key":"__test_readiness"}),
  )
  .await;
  let tasks: Value = client
    .get(nodes[3].url("/tasks"))
    .send()
    .await
    .unwrap()
    .sonic_json()
    .await
    .unwrap();
  assert_eq!(tasks["ok"], true, "remote task API failed: {tasks}");
  for (index, node) in nodes.iter().enumerate() {
    let groups: Value = client
      .get(node.url("/groups"))
      .send()
      .await
      .unwrap()
      .sonic_json()
      .await
      .unwrap();
    let expected = if index < 3 {
      json!(["tasks", "users"])
    } else {
      json!(["orders"])
    };
    assert_eq!(groups["groups"], expected);
    assert_eq!(
      groups["cluster_groups"],
      json!(["orders", "tasks", "users"])
    );
    for (group, value) in [("users", "Alice"), ("orders", "order-1")] {
      let read = post_until_ok(
        &client,
        &node.url("/read"),
        &json!({"group_id":group, "key":"same-key"}),
      )
      .await;
      assert_eq!(read["value"], value);
    }
    assert!(
      !node
        .directory
        .join(if index < 3 { "db/orders" } else { "db/users" })
        .exists()
    );
  }
  let forbidden = client
    .post(nodes[0].url("/openraft/membership/remove"))
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .body(sonic_rs::to_vec(&json!({"node_id":nodes[0].id})).unwrap())
    .send()
    .await
    .unwrap();
  assert_eq!(forbidden.status(), reqwest::StatusCode::CONFLICT);
  let committed = post_until_ok(
    &client,
    &nodes[3].url("/write"),
    &json!({"group_id":"users", "key":"before-failover", "value":"committed"}),
  )
  .await;
  let leader = committed["target_node_id"].as_str().unwrap();
  let leader_index = nodes
    .iter()
    .position(|node| node.id.as_str() == leader)
    .unwrap();
  nodes[leader_index].stop();
  post_until_ok(
    &client,
    &nodes[3].url("/write"),
    &json!({"group_id":"users", "key":"after-failover", "value":"survived"}),
  )
  .await;
  nodes[leader_index].start(&layout_path);
  let read = post_until_ok(
    &client,
    &nodes[leader_index].url("/read"),
    &json!({"group_id":"users", "key":"after-failover"}),
  )
  .await;
  assert_eq!(read["value"], "survived");
  let update = post_until_ok(
    &client,
    &nodes[3].url("/update"),
    &json!({"group_id":"users", "key":"same-key", "value":"Bob"}),
  )
  .await;
  assert_eq!(update["value"], "Bob");
  post_until_ok(
    &client,
    &nodes[3].url("/delete"),
    &json!({"group_id":"users", "key":"same-key"}),
  )
  .await;
  let read = post_until_ok(
    &client,
    &nodes[3].url("/read"),
    &json!({"group_id":"users", "key":"same-key"}),
  )
  .await;
  assert_eq!(read["found"], false);
  let orders = post_until_ok(
    &client,
    &nodes[0].url("/read"),
    &json!({"group_id":"orders", "key":"same-key"}),
  )
  .await;
  assert_eq!(orders["value"], "order-1");
}
