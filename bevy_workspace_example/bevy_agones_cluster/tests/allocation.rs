#![cfg(unix)]

use std::{
  env, fs,
  os::unix::fs::PermissionsExt,
  path::PathBuf,
  process::{Command, Output},
};

use bevy_agones_cluster::{SESSION_TOKEN_ANNOTATION, protocol::Connection};
use serde_json::{Value, json};

struct KubectlStub {
  directory: PathBuf,
}

impl KubectlStub {
  fn new() -> Self {
    let stub = Self {
      directory: env::temp_dir().join(format!("bevy-allocation-test-{}", uuid::Uuid::new_v4())),
    };
    fs::create_dir(&stub.directory).unwrap();
    let executable = stub.directory.join("kubectl");
    fs::write(
      &executable,
      "#!/bin/sh\n/bin/cat > \"$BEVY_TEST_REQUEST\"\nprintf '%s' \"$BEVY_TEST_RESPONSE\"\nprintf \
       '%s' \"$BEVY_TEST_ERROR\" >&2\nexit \"$BEVY_TEST_EXIT\"\n",
    )
    .unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    stub
  }

  fn allocate(&self, response: Value, exit: i32) -> Output {
    let mut paths = vec![self.directory.clone()];
    paths.extend(env::split_paths(&env::var_os("PATH").unwrap_or_default()));
    Command::new(env!("CARGO_BIN_EXE_clusterctl"))
      .args(["allocate", "test-games", "test-fleet"])
      .env("PATH", env::join_paths(paths).unwrap())
      .env("BEVY_TEST_REQUEST", self.directory.join("request.json"))
      .env(
        "BEVY_TEST_RESPONSE",
        serde_json::to_string(&response).unwrap(),
      )
      .env("BEVY_TEST_ERROR", if exit == 0 { "" } else { "Forbidden" })
      .env("BEVY_TEST_EXIT", exit.to_string())
      .output()
      .unwrap()
  }
}

impl Drop for KubectlStub {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.directory);
  }
}

fn allocated() -> Value {
  json!({"status": {
    "state": "Allocated",
    "gameServerName": "test-fleet-123",
    "address": "192.0.2.1",
    "ports": [{ "name": "game", "port": 7123 }]
  }})
}

#[test]
fn allocation_contract_connects_room_credential_to_selected_ready_server() {
  let stub = KubectlStub::new();
  let output = stub.allocate(allocated(), 0);
  assert!(
    output.status.success(),
    "{}",
    String::from_utf8_lossy(&output.stderr)
  );
  let connection: Connection = serde_json::from_slice(&output.stdout).unwrap();
  assert_eq!(connection.game_server, "test-fleet-123");
  assert_eq!(connection.address, "192.0.2.1");
  assert_eq!(connection.port, 7123);
  uuid::Uuid::parse_str(&connection.token).unwrap();
  let request: Value =
    serde_json::from_slice(&fs::read(stub.directory.join("request.json")).unwrap()).unwrap();
  assert_eq!(request["apiVersion"], "allocation.agones.dev/v1");
  assert_eq!(request["metadata"]["namespace"], "test-games");
  assert_eq!(
    request["spec"]["selectors"][0]["matchLabels"]["agones.dev/fleet"],
    "test-fleet"
  );
  assert_eq!(request["spec"]["selectors"][0]["gameServerState"], "Ready");
  assert_eq!(
    request["spec"]["metadata"]["annotations"][SESSION_TOKEN_ANNOTATION],
    connection.token
  );
}

#[test]
fn unavailable_capacity_does_not_produce_a_connection_file() {
  let output = KubectlStub::new().allocate(json!({ "status": { "state": "UnAllocated" } }), 0);
  assert!(!output.status.success());
  assert!(output.stdout.is_empty());
  assert!(String::from_utf8_lossy(&output.stderr).contains("no Ready room available"));
}

#[test]
fn api_permission_errors_are_reported() {
  let output = KubectlStub::new().allocate(json!({}), 1);
  assert!(!output.status.success());
  assert!(output.stdout.is_empty());
  assert!(String::from_utf8_lossy(&output.stderr).contains("Forbidden"));
}

#[test]
fn invalid_allocation_endpoints_are_rejected() {
  let stub = KubectlStub::new();
  let mut response = allocated();
  response["status"]["ports"][0]["port"] = json!(70000);
  assert!(!stub.allocate(response, 0).status.success());
  let mut response = allocated();
  response["status"]["address"] = json!("");
  assert!(!stub.allocate(response, 0).status.success());
}
