use std::{
  collections::BTreeMap,
  net::TcpListener,
  path::{Path, PathBuf},
  process::{Child, Command, Stdio},
  time::Duration,
};

use openraft::BasicNode;
use openraft_libp2p_cluster::{
  NodeId, http_client::JsonResponseExt, sharding::ShardLayout, tls_security::IdentityManifest,
};
use sonic_rs::{JsonValueTrait, Value, json};

fn generate_bundle(path: &Path) -> IdentityManifest {
  let result = Command::new(env!("CARGO_BIN_EXE_olpc-tls-keygen"))
    .arg("--out")
    .arg(path)
    .output()
    .unwrap();
  assert!(
    result.status.success(),
    "{}",
    String::from_utf8_lossy(&result.stderr)
  );
  sonic_rs::from_slice(&result.stdout).unwrap()
}

struct Node {
  id: NodeId,
  directory: PathBuf,
  port: u16,
  http_port: u16,
  websocket: bool,
  child: Option<Child>,
}

impl Node {
  fn new(root: &Path, index: usize, websocket: bool, reservations: &mut Vec<TcpListener>) -> Self {
    let directory = root.join(format!("node-{index}"));
    std::fs::create_dir(&directory).unwrap();
    let identity = generate_bundle(&directory.join("identity"));
    let listen = TcpListener::bind("127.0.0.1:0").unwrap();
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let node = Self {
      id: NodeId::new(identity.peer_id),
      directory,
      port: listen.local_addr().unwrap().port(),
      http_port: http.local_addr().unwrap().port(),
      websocket,
      child: None,
    };
    reservations.extend([listen, http]);
    node
  }

  fn listen(&self) -> String {
    format!(
      "/ip4/127.0.0.1/tcp/{}{}",
      self.port,
      if self.websocket { "/ws" } else { "" }
    )
  }

  fn address(&self) -> String {
    let address = self
      .listen()
      .replacen("/ip4/127.0.0.1", "/dns4/localhost", 1);
    format!("{address}/p2p/{}", self.id)
  }

  fn url(&self, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", self.http_port)
  }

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
          &self.listen(),
          "--http",
          &format!("127.0.0.1:{}", self.http_port),
          "--http-insecure-development",
          "--disable-sqlite-cache",
          "--no-tokio-console",
          "--tls-require-post-quantum",
          "--raft-keepalive-ms",
          "100",
          "--raft-election-timeout-min-ms",
          "500",
          "--raft-election-timeout-max-ms",
          "1500",
          "--shard-split-keys",
          "0",
          "--disable-shard-auto-balance",
        ])
        .arg("--tls-identity")
        .arg(self.directory.join("identity"))
        .arg("--db")
        .arg(self.directory.join("db"))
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
}

impl Drop for Node {
  fn drop(&mut self) {
    self.stop();
  }
}

async fn post_until(client: &reqwest::Client, node: &Node, path: &str, body: Value) -> Value {
  let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
  loop {
    if let Ok(response) = client
      .post(node.url(path))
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
      "TLS node request timed out: {}",
      std::fs::read_to_string(node.directory.join("node.log")).unwrap()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
  }
}

#[tokio::test]
async fn generated_tls_identities_support_tcp_and_websocket_raft_failover_and_clients() {
  for websocket in [false, true] {
    let directory = tempfile::tempdir().unwrap();
    let mut reservations = Vec::new();
    let mut nodes: Vec<_> = (0 .. 3)
      .map(|index| Node::new(directory.path(), index, websocket, &mut reservations))
      .collect();
    let members: BTreeMap<_, _> = nodes
      .iter()
      .map(|node| {
        (
          node.id.clone(),
          BasicNode {
            addr: node.address(),
          },
        )
      })
      .collect();
    let layout = ShardLayout {
      groups: BTreeMap::from([("tasks".into(), members.clone()), ("users".into(), members)]),
    };
    let layout_path = directory.path().join("layout.json");
    std::fs::write(&layout_path, sonic_rs::to_vec(&layout).unwrap()).unwrap();
    drop(reservations);
    for node in &mut nodes {
      node.start(&layout_path);
    }
    let client = reqwest::Client::builder()
      .timeout(Duration::from_secs(5))
      .build()
      .unwrap();
    let committed = post_until(
      &client,
      &nodes[0],
      "/write",
      json!({"group_id":"users", "key":"before", "value":"committed"}),
    )
    .await;
    let client_bundle = directory.path().join("client-identity");
    generate_bundle(&client_bundle);
    let address = nodes[1].address();
    let cli_bundle = client_bundle.clone();
    let kv = tokio::task::spawn_blocking(move || {
      Command::new(env!("CARGO_BIN_EXE_olpc-kv"))
        .args([
          "--addr",
          &address,
          "--group",
          "users",
          "--tls-require-post-quantum",
        ])
        .arg("--tls-identity")
        .arg(cli_bundle)
        .args(["set", "cli", "tls-value"])
        .output()
        .unwrap()
    })
    .await
    .unwrap();
    assert!(
      kv.status.success(),
      "{}",
      String::from_utf8_lossy(&kv.stderr)
    );
    assert!(
      String::from_utf8_lossy(&kv.stdout).contains("ok: true"),
      "{}",
      String::from_utf8_lossy(&kv.stdout)
    );
    let address = nodes[2].address();
    let status_deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
      let address = address.clone();
      let client_bundle = client_bundle.clone();
      let status = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_olpc-status"))
          .args([
            "--addr",
            &address,
            "--group",
            "users",
            "--tls-require-post-quantum",
          ])
          .arg("--tls-identity")
          .arg(client_bundle)
          .output()
          .unwrap()
      })
      .await
      .unwrap();
      if status.status.success()
        && String::from_utf8_lossy(&status.stdout).contains("current_leader: Some")
      {
        break;
      }
      assert!(
        tokio::time::Instant::now() < status_deadline,
        "TLS metrics did not report a leader: stdout={} stderr={}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
      );
      tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let leader = nodes
      .iter()
      .position(|node| Some(node.id.as_str()) == committed["target_node_id"].as_str())
      .unwrap();
    nodes[leader].stop();
    let survivor = (leader + 1) % nodes.len();
    post_until(
      &client,
      &nodes[survivor],
      "/write",
      json!({"group_id":"users", "key":"after", "value":"survived"}),
    )
    .await;
    nodes[leader].start(&layout_path);
    for (key, expected) in [
      ("before", "committed"),
      ("after", "survived"),
      ("cli", "tls-value"),
    ] {
      let result = post_until(
        &client,
        &nodes[leader],
        "/read",
        json!({"group_id":"users", "key":key}),
      )
      .await;
      assert_eq!(result["value"], expected);
    }
  }
}
