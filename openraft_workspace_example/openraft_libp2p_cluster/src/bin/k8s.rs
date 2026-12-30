use std::{
  path::PathBuf,
  time::{Duration, Instant},
};

use anyhow::{Context, bail, ensure};
use clap::Parser;
use openraft_libp2p_cluster::{
  kubernetes::{CapacityPolicy, CapacitySnapshot},
  metadata::MetadataRecord,
};
use serde::de::DeserializeOwned;
use sonic_rs::{JsonValueTrait, Value};

#[derive(Parser)]
#[command(about = "Monitor Raft shard capacity and grow a Kubernetes capacity StatefulSet")]
struct Opt {
  #[arg(long, default_value = "olpc-clusters")]
  namespace: String,
  #[arg(long)]
  context: Option<String>,
  #[arg(long, default_value = "kubectl")]
  kubectl: PathBuf,
  #[arg(long, default_value = "shop")]
  cluster: String,
  #[arg(long, default_value = "olpc-data")]
  base_statefulset: String,
  #[arg(long, default_value = "olpc-capacity")]
  capacity_statefulset: String,
  #[arg(long, default_value_t = 8)]
  groups_per_node: u64,
  #[arg(long, default_value_t = 2 * 1024 * 1024 * 1024)]
  bytes_per_node: u64,
  #[arg(long, default_value_t = 24)]
  max_capacity_nodes: u64,
  #[arg(long, default_value_t = 3)]
  scale_step: u64,
  #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(1..))]
  interval_secs: u64,
  #[arg(long, default_value_t = 120)]
  cooldown_secs: u64,
  #[arg(long, help = "Keep monitoring until interrupted")]
  watch: bool,
  #[arg(long, help = "Apply scale changes; otherwise only print the plan")]
  apply: bool,
}

impl Opt {
  async fn command(&self, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let mut command = tokio::process::Command::new(&self.kubectl);
    command.args(["--namespace", &self.namespace, "--request-timeout=120s"]);
    if let Some(context) = &self.context {
      command.args(["--context", context]);
    }
    let output = tokio::time::timeout(
      Duration::from_secs(125),
      command.args(args).kill_on_drop(true).output(),
    )
    .await
    .context("kubectl timed out")?
    .context("run kubectl")?;
    ensure!(
      output.status.success(),
      "kubectl failed: {}",
      String::from_utf8_lossy(&output.stderr)
    );
    Ok(output.stdout)
  }

  async fn json<T: DeserializeOwned>(&self, args: &[&str]) -> anyhow::Result<T> {
    sonic_rs::from_slice(&self.command(args).await?).context("decode kubectl response")
  }

  async fn metadata(&self) -> anyhow::Result<MetadataRecord> {
    for ordinal in 0 .. 3 {
      let path = format!(
        "/api/v1/namespaces/{}/pods/olpc-meta-{ordinal}:3000/proxy/metadata/{}",
        self.namespace, self.cluster
      );
      if let Ok(record) = self.json(&["get", "--raw", &path]).await {
        return Ok(record);
      }
    }
    bail!("no metadata leader available")
  }

  async fn reconcile(&self, last_scale: Option<Instant>) -> anyhow::Result<bool> {
    let metadata = self.metadata().await?;
    ensure!(
      metadata.settings.auto_balance,
      "enable SHARD_AUTO_BALANCE=true before autoscaling"
    );
    ensure!(
      metadata.settings.split_bytes > 0,
      "metadata byte split threshold is disabled"
    );
    let base: Value = self
      .json(&["get", "statefulset", &self.base_statefulset, "-o", "json"])
      .await?;
    let capacity: Value = self
      .json(&[
        "get",
        "statefulset",
        &self.capacity_statefulset,
        "-o",
        "json",
      ])
      .await?;
    let base_nodes = base["spec"]["replicas"]
      .as_u64()
      .context("base replicas missing")?;
    let current = capacity["spec"]["replicas"]
      .as_u64()
      .context("capacity replicas missing")?;
    let path = format!(
      "/api/v1/namespaces/{}/services/http:olpc-api:3000/proxy/shards/capacity",
      self.namespace
    );
    let snapshot: CapacitySnapshot = self.json(&["get", "--raw", &path]).await?;
    ensure!(
      snapshot.topology_version >= metadata.topology.version,
      "capacity topology is stale"
    );
    let plan = CapacityPolicy {
      shard_bytes: metadata.settings.split_bytes,
      groups_per_node: self.groups_per_node,
      bytes_per_node: self.bytes_per_node,
      max_capacity_nodes: self.max_capacity_nodes,
      scale_step: self.scale_step,
    }
    .plan(&snapshot, base_nodes, current)?;
    let ready = [&base, &capacity].into_iter().all(|set| {
      set["status"]["readyReplicas"].as_u64().unwrap_or(0)
        == set["spec"]["replicas"].as_u64().unwrap_or(0)
        && set["status"]["observedGeneration"].as_u64().unwrap_or(0)
          >= set["metadata"]["generation"].as_u64().unwrap_or(1)
    });
    let cooling_down =
      last_scale.is_some_and(|last| last.elapsed() < Duration::from_secs(self.cooldown_secs));
    println!(
      "{}",
      sonic_rs::json!({"plan": plan, "ready": ready, "cooling_down": cooling_down,
      "migrating": snapshot.migrating, "apply": self.apply})
    );
    if !self.apply || !ready || cooling_down || plan.target_capacity_nodes <= current {
      return Ok(false);
    }
    let current_arg = format!("--current-replicas={current}");
    let target_arg = format!("--replicas={}", plan.target_capacity_nodes);
    let resource_version = capacity["metadata"]["resourceVersion"]
      .as_str()
      .context("resource version missing")?;
    let version_arg = format!("--resource-version={resource_version}");
    self
      .command(&[
        "scale",
        "statefulset",
        &self.capacity_statefulset,
        &current_arg,
        &target_arg,
        &version_arg,
      ])
      .await?;
    Ok(true)
  }

  async fn run(&self) -> anyhow::Result<()> {
    for name in [
      &self.namespace,
      &self.base_statefulset,
      &self.capacity_statefulset,
    ] {
      ensure!(
        !name.is_empty()
          && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
        "invalid Kubernetes resource name"
      );
    }
    ensure!(
      openraft_libp2p_cluster::sharding::valid_group_id(&self.cluster),
      "invalid metadata cluster id"
    );
    ensure!(
      self.base_statefulset != self.capacity_statefulset,
      "base and capacity sets must differ"
    );
    let mut last_scale = None;
    let mut interval = tokio::time::interval(Duration::from_secs(self.interval_secs));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
      interval.tick().await;
      match self.reconcile(last_scale).await {
        Ok(true) => last_scale = Some(Instant::now()),
        Ok(false) => {}
        Err(error) if self.watch => eprintln!("capacity observation failed; retrying: {error:#}"),
        Err(error) => return Err(error),
      }
      if !self.watch {
        return Ok(());
      }
    }
  }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
  let opt = Opt::parse();
  tokio::select! {
    result = opt.run() => result,
    result = tokio::signal::ctrl_c() => result.context("listen for shutdown"),
  }
}

#[cfg(all(test, unix))]
mod tests {
  use std::{fs, os::unix::fs::PermissionsExt};

  use super::*;

  fn mock_client(directory: &std::path::Path, ready: u64, unavailable: bool) -> Opt {
    let executable = directory.join("kubectl");
    let record = directory.join("scaled");
    let source = format!(
      r#"#!/bin/sh
case "$*" in
  *metadata/shop*)
    echo '{{"cluster_id":"shop","version":1,"layout":{{"groups":{{}}}},"topology":{{"version":1,"next_group_seq":1,"groups":{{}}}},"settings":{{"split_keys":0,"split_bytes":512,"max_groups_per_collection":64,"migration_cooldown_ms":15000,"auto_balance":true,"node_stability_ms":5000,"failure_grace_ms":30000}}}}' ;;
  *get\ statefulset\ olpc-data*)
    echo '{{"metadata":{{"generation":1}},"spec":{{"replicas":3}},"status":{{"readyReplicas":3,"observedGeneration":1}}}}' ;;
  *get\ statefulset\ olpc-capacity*)
    echo '{{"metadata":{{"generation":1,"resourceVersion":"42"}},"spec":{{"replicas":1}},"status":{{"readyReplicas":{ready},"observedGeneration":1}}}}' ;;
  *shards/capacity*)
    if [ '{unavailable}' = true ]; then exit 1; fi
    echo '{{"topology_version":1,"migrating":false,"groups":[{{"group_id":"users","bytes":4096,"replicas":3,"splittable":true}}]}}' ;;
  *scale*) printf '%s' "$*" > '{record}' ;;
  *) exit 2 ;;
esac
"#,
      record = record.display()
    );
    fs::write(&executable, source).unwrap();
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
    Opt::parse_from([
      "olpc-k8s",
      "--kubectl",
      executable.to_str().unwrap(),
      "--groups-per-node",
      "2",
      "--bytes-per-node",
      "1024",
    ])
  }

  #[tokio::test]
  async fn dry_run_and_unready_or_unavailable_cluster_do_not_scale() {
    let directory = tempfile::tempdir().unwrap();
    let mut opt = mock_client(directory.path(), 1, false);
    assert!(!opt.reconcile(None).await.unwrap());
    assert!(!directory.path().join("scaled").exists());
    opt = mock_client(directory.path(), 0, false);
    opt.apply = true;
    assert!(!opt.reconcile(None).await.unwrap());
    opt = mock_client(directory.path(), 1, true);
    opt.apply = true;
    assert!(opt.reconcile(None).await.is_err());
    assert!(!directory.path().join("scaled").exists());
  }

  #[tokio::test]
  async fn scales_with_preconditions_and_observes_cooldown() {
    let directory = tempfile::tempdir().unwrap();
    let mut opt = mock_client(directory.path(), 1, false);
    opt.apply = true;
    assert!(!opt.reconcile(Some(Instant::now())).await.unwrap());
    assert!(opt.reconcile(None).await.unwrap());
    let command = fs::read_to_string(directory.path().join("scaled")).unwrap();
    assert!(command.contains("--current-replicas=1 --replicas=4 --resource-version=42"));
  }
}
