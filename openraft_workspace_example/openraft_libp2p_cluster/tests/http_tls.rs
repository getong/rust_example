use std::{
  net::TcpListener,
  path::Path,
  process::{Child, Command, Stdio},
  time::{Duration, SystemTime, UNIX_EPOCH},
};

use openraft_libp2p_cluster::http_client::JsonResponseExt;
use sonic_rs::{JsonValueTrait, Value, json};

struct Server(Child);

impl Drop for Server {
  fn drop(&mut self) {
    let _ = self.0.kill();
    let _ = self.0.wait();
  }
}

fn openssl_certificate(directory: &Path) -> anyhow::Result<()> {
  let status = Command::new("openssl")
    .args([
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-sha256",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=localhost",
      "-addext",
      "subjectAltName=DNS:localhost,IP:127.0.0.1",
      "-addext",
      "basicConstraints=critical,CA:FALSE",
      "-addext",
      "extendedKeyUsage=serverAuth",
      "-keyout",
    ])
    .arg(directory.join("key.pem"))
    .arg("-out")
    .arg(directory.join("cert.pem"))
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .status()?;
  anyhow::ensure!(status.success(), "generate test TLS certificate");
  Ok(())
}

#[tokio::test]
async fn native_https_enforces_authentication_roles_and_recovery_configuration()
-> anyhow::Result<()> {
  let directory = tempfile::tempdir()?;
  openssl_certificate(directory.path())?;
  let key = directory.path().join("node.key");
  let identity = Command::new(env!("CARGO_BIN_EXE_olpc-peer-id"))
    .arg("--key")
    .arg(&key)
    .arg("--create")
    .output()?;
  anyhow::ensure!(identity.status.success(), "create test node identity");
  let node_id = String::from_utf8(identity.stdout)?.trim().to_owned();
  let p2p_reservation = TcpListener::bind("127.0.0.1:0")?;
  let http_reservation = TcpListener::bind("127.0.0.1:0")?;
  let listen = format!(
    "/ip4/127.0.0.1/tcp/{}",
    p2p_reservation.local_addr()?.port()
  );
  let http = http_reservation.local_addr()?;
  let expires = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 3600;
  let admin = "test-admin-token-012345678901234567890123456789";
  let recovery = "test-recovery-token-01234567890123456789012345";
  let reader = "test-reader-token-01234567890123456789012345678";
  let credentials = directory.path().join("credentials.json");
  std::fs::write(
    &credentials,
    sonic_rs::to_vec(&json!([
      {"subject":"admin", "role":"admin", "token":admin, "expires_unix_secs":expires},
      {"subject":"recovery", "role":"recovery", "token":recovery, "expires_unix_secs":expires},
      {"subject":"reader", "role":"reader", "token":reader, "expires_unix_secs":expires}
    ]))?,
  )?;
  let log_file = directory.path().join("node.log");
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o600))?;
  }
  let log = std::fs::File::create(&log_file)?;
  drop(p2p_reservation);
  drop(http_reservation);
  let mut server = Server(
    Command::new(env!("CARGO_BIN_EXE_openraft_libp2p_cluster"))
      .args([
        "--id",
        &node_id,
        "--listen",
        &listen,
        "--http",
        &http.to_string(),
        "--bootstrap-node",
        &format!("{node_id}={listen}/p2p/{node_id}"),
        "--disable-sqlite-cache",
        "--no-tokio-console",
        "--allow-durability-downgrade",
      ])
      .arg("--db")
      .arg(directory.path().join("db"))
      .arg("--key")
      .arg(key)
      .arg("--http-auth-file")
      .arg(credentials)
      .arg("--http-tls-cert")
      .arg(directory.path().join("cert.pem"))
      .arg("--http-tls-key")
      .arg(directory.path().join("key.pem"))
      .env("RUST_LOG", "warn")
      .stdout(Stdio::from(log.try_clone()?))
      .stderr(Stdio::from(log))
      .spawn()?,
  );
  let certificate =
    reqwest::Certificate::from_pem(&std::fs::read(directory.path().join("cert.pem"))?)?;
  let client = reqwest::Client::builder()
    .add_root_certificate(certificate)
    .timeout(Duration::from_secs(3))
    .build()?;
  let base = format!("https://{http}");
  let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
  loop {
    let health = client.get(format!("{base}/health")).send().await;
    if health
      .as_ref()
      .is_ok_and(|response| response.status() == 204)
    {
      break;
    }
    anyhow::ensure!(
      server.0.try_wait()?.is_none(),
      "HTTPS node exited: {}",
      std::fs::read_to_string(&log_file)?
    );
    anyhow::ensure!(
      tokio::time::Instant::now() < deadline,
      "HTTPS startup timed out: {health:?}; {}",
      std::fs::read_to_string(&log_file)?
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
  let config = format!("{base}/config");
  let missing = client.get(&config).send().await?;
  assert_eq!(missing.status(), 401);
  assert!(missing.headers().contains_key("x-request-id"));
  assert_eq!(
    client
      .post(&config)
      .bearer_auth(reader)
      .send()
      .await?
      .status(),
    403
  );
  let current: Value = client
    .get(&config)
    .bearer_auth(admin)
    .send()
    .await?
    .sonic_json()
    .await?;
  let version = current["config"]["version"]
    .as_u64()
    .ok_or_else(|| anyhow::anyhow!("missing config version"))?;
  for (token, sync, expected_version, status) in [
    (admin, false, version, 403),
    (recovery, false, version, 200),
    (admin, true, version + 1, 200),
  ] {
    let response = client
      .post(&config)
      .bearer_auth(token)
      .header("content-type", "application/json")
      .body(sonic_rs::to_vec(
        &json!({"expected_version":expected_version,"rocksdb_sync_writes":sync}),
      )?)
      .send()
      .await?;
    assert_eq!(response.status(), status);
  }
  for definition in include_str!("../src/http/mod.rs").split(".route(").skip(1) {
    let route = definition
      .trim_start()
      .strip_prefix('"')
      .and_then(|definition| definition.split_once('"'))
      .map(|(route, _)| route)
      .expect("registered routes must have an explicit path for this coverage check");
    if route == "/health" {
      continue;
    }
    let method = if definition
      .split_once(',')
      .is_some_and(|(_, handler)| handler.trim_start().starts_with("get("))
    {
      reqwest::Method::GET
    } else {
      reqwest::Method::POST
    };
    let response = client
      .request(method, format!("{base}{route}"))
      .send()
      .await?;
    assert!(
      matches!(response.status().as_u16(), 401 | 403 | 429),
      "unauthenticated registered route {route} returned {}",
      response.status()
    );
    assert!(response.headers().contains_key("x-request-id"), "{route}");
  }
  Ok(())
}
