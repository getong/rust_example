use std::{collections::BTreeMap, path::Path, time::Duration};

use anyhow::{Context, anyhow, ensure};
use openraft::async_runtime::WatchReceiver;
use serde::{Deserialize, Serialize};

use crate::{
  GroupRegistry,
  app::Opt,
  groups,
  http_client::JsonResponseExt,
  network::transport::Libp2pNetworkFactory,
  sharding::{ShardLayout, ShardTopology},
  signal::ShutdownRx,
};

pub const GROUP_ID: &str = "metadata";
pub const KEY_PREFIX: &str = "\0__metadata/";
const BOOTSTRAP_FILE: &str = "metadata-bootstrap.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardSettings {
  pub split_keys: u64,
  #[serde(default = "crate::sharding::default_shard_split_bytes")]
  pub split_bytes: u64,
  pub max_groups_per_collection: usize,
  pub migration_cooldown_ms: u64,
  pub auto_balance: bool,
  pub node_stability_ms: u64,
  pub failure_grace_ms: u64,
}

impl ShardSettings {
  fn from_opt(opt: &Opt) -> Self {
    Self {
      split_keys: opt.shard_split_keys,
      split_bytes: opt.shard_split_bytes,
      max_groups_per_collection: opt.shard_max_groups_per_collection,
      migration_cooldown_ms: opt.shard_migration_cooldown_ms,
      auto_balance: !opt.disable_shard_auto_balance,
      node_stability_ms: opt.shard_node_stability_ms,
      failure_grace_ms: opt.shard_failure_grace_ms,
    }
  }

  fn apply(&self, opt: &mut Opt) {
    opt.shard_split_keys = self.split_keys;
    opt.shard_split_bytes = self.split_bytes;
    opt.shard_max_groups_per_collection = self.max_groups_per_collection;
    opt.shard_migration_cooldown_ms = self.migration_cooldown_ms;
    opt.disable_shard_auto_balance = !self.auto_balance;
    opt.shard_node_stability_ms = self.node_stability_ms;
    opt.shard_failure_grace_ms = self.failure_grace_ms;
  }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetadataRecord {
  pub cluster_id: String,
  pub version: u64,
  pub layout: ShardLayout,
  pub topology: ShardTopology,
  pub settings: ShardSettings,
  #[serde(default)]
  pub config: BTreeMap<String, sonic_rs::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MetadataUpdate {
  pub expected_version: u64,
  pub layout: ShardLayout,
  pub topology: ShardTopology,
  pub settings: ShardSettings,
  #[serde(default)]
  pub config: BTreeMap<String, sonic_rs::Value>,
}

impl MetadataUpdate {
  pub fn validate(&self, cluster_id: &str) -> anyhow::Result<()> {
    ensure!(
      crate::sharding::valid_group_id(cluster_id),
      "invalid metadata cluster id"
    );
    ensure!(
      !self.layout.groups.contains_key(GROUP_ID),
      "metadata is a reserved group id"
    );
    self.layout.validate()?;
    self.topology.validate(&self.layout)?;
    ensure!(
      !self.topology.groups.contains_key(GROUP_ID)
        && self.layout.groups.keys().all(|collection| self
          .topology
          .groups
          .values()
          .any(|group| &group.collection == collection)),
      "topology must cover every collection and exclude the reserved metadata group"
    );
    Ok(())
  }
}

impl MetadataRecord {
  fn as_update(&self) -> MetadataUpdate {
    MetadataUpdate {
      expected_version: self.version,
      layout: self.layout.clone(),
      topology: self.topology.clone(),
      settings: self.settings.clone(),
      config: self.config.clone(),
    }
  }

  fn validate(&self, cluster_id: &str) -> anyhow::Result<()> {
    ensure!(
      self.cluster_id == cluster_id,
      "metadata belongs to another cluster"
    );
    ensure!(self.version > 0, "invalid metadata record version");
    self.as_update().validate(cluster_id)
  }
}

pub fn record_key(cluster_id: &str) -> String {
  format!("{KEY_PREFIX}{cluster_id}")
}

pub(crate) fn next_record(
  cluster_id: &str,
  previous: Option<&str>,
  update: MetadataUpdate,
) -> anyhow::Result<MetadataRecord> {
  update.validate(cluster_id)?;
  let previous: Option<MetadataRecord> = previous.map(sonic_rs::from_str).transpose()?;
  let version = previous.as_ref().map_or(0, |record| record.version);
  ensure!(
    version == update.expected_version,
    "metadata version conflict"
  );
  if let Some(previous) = previous {
    ensure!(
      previous
        .layout
        .groups
        .iter()
        .all(|(group, members)| update.layout.groups.get(group) == Some(members)),
      "existing collection layout cannot be removed or changed"
    );
    ensure!(
      update.topology.version >= previous.topology.version,
      "topology version regression"
    );
    ensure!(
      update.topology.version != previous.topology.version || update.topology == previous.topology,
      "conflicting topology at the same version"
    );
  }
  Ok(MetadataRecord {
    cluster_id: cluster_id.into(),
    version: version
      .checked_add(1)
      .context("metadata version exhausted")?,
    layout: update.layout,
    topology: update.topology,
    settings: update.settings,
    config: update.config,
  })
}

#[derive(Clone)]
pub struct MetadataClient {
  http: reqwest::Client,
  endpoints: Vec<String>,
}

impl MetadataClient {
  pub fn new(endpoints: &[String]) -> anyhow::Result<Self> {
    ensure!(
      !endpoints.is_empty(),
      "at least one --metadata-node is required"
    );
    for endpoint in endpoints {
      let url = reqwest::Url::parse(endpoint).context("invalid metadata HTTP endpoint")?;
      ensure!(
        matches!(url.scheme(), "http" | "https")
          && url.host_str().is_some()
          && url.query().is_none()
          && url.fragment().is_none()
          && url.path() == "/"
          && url.username().is_empty()
          && url.password().is_none(),
        "metadata endpoint must be an HTTP(S) origin, e.g. https://127.0.0.1:3100"
      );
    }
    Ok(Self {
      http: crate::http_client::authenticated_client_builder()?
        .timeout(Duration::from_secs(5))
        .build()?,
      endpoints: endpoints
        .iter()
        .map(|url| url.trim_end_matches('/').into())
        .collect(),
    })
  }

  pub async fn get(&self, cluster_id: &str) -> anyhow::Result<Option<MetadataRecord>> {
    ensure!(
      crate::sharding::valid_group_id(cluster_id),
      "invalid metadata cluster id"
    );
    let mut last_error = String::new();
    for endpoint in &self.endpoints {
      match self
        .http
        .get(format!("{endpoint}/metadata/{cluster_id}"))
        .send()
        .await
      {
        Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => return Ok(None),
        Ok(response) if response.status().is_success() => {
          let record: MetadataRecord = response
            .sonic_json()
            .await
            .context("decode metadata record")?;
          record.validate(cluster_id)?;
          return Ok(Some(record));
        }
        Ok(response) => last_error = format!("{endpoint}: {}", response.status()),
        Err(error) => last_error = format!("{endpoint}: {error}"),
      }
    }
    Err(anyhow!("metadata cluster unavailable: {last_error}"))
  }

  pub async fn update(
    &self,
    cluster_id: &str,
    update: &MetadataUpdate,
  ) -> anyhow::Result<MetadataRecord> {
    update.validate(cluster_id)?;
    let mut last_error = String::new();
    for endpoint in &self.endpoints {
      match self
        .http
        .post(format!("{endpoint}/metadata/{cluster_id}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(sonic_rs::to_vec(update).context("encode metadata update")?)
        .send()
        .await
      {
        Ok(response) if response.status().is_success() => {
          let record: MetadataRecord = response
            .sonic_json()
            .await
            .context("decode metadata update")?;
          record.validate(cluster_id)?;
          return Ok(record);
        }
        Ok(response) if response.status() == reqwest::StatusCode::CONFLICT => {
          return Err(anyhow!("metadata version conflict or topology regression"));
        }
        Ok(response) => last_error = format!("{endpoint}: {}", response.status()),
        Err(error) => last_error = format!("{endpoint}: {error}"),
      }
    }
    Err(anyhow!("metadata update failed: {last_error}"))
  }
}

pub async fn run(opt: Opt) -> anyhow::Result<()> {
  crate::app::run_node(opt, true).await
}

pub(crate) fn check_node_role(db: &Path, metadata_only: bool) -> anyhow::Result<()> {
  std::fs::create_dir_all(db).context("create node database directory")?;
  let role = if metadata_only { "metadata" } else { "data" };
  let path = db.join("node-role");
  if path.exists() {
    ensure!(
      std::fs::read_to_string(&path)?.trim() == role,
      "database belongs to a different node role"
    );
  } else {
    for entry in std::fs::read_dir(db)? {
      let entry = entry?;
      if entry.path().join("CURRENT").exists() || entry.path().join("snapshots").is_dir() {
        ensure!(
          (entry.file_name() == GROUP_ID) == metadata_only,
          "database contains groups for a different node role"
        );
      }
    }
    std::fs::write(path, role).context("persist node role")?;
  }
  Ok(())
}

fn persist_bootstrap(db: &Path, record: &MetadataRecord) -> anyhow::Result<()> {
  let path = db.join(BOOTSTRAP_FILE);
  if path.exists() {
    let previous: MetadataRecord = sonic_rs::from_slice(&std::fs::read(&path)?)?;
    ensure!(
      previous.cluster_id == record.cluster_id,
      "database is registered to another metadata cluster"
    );
    ensure!(
      previous.version <= record.version,
      "metadata cache version regression"
    );
    ensure!(
      previous.version != record.version || previous == *record,
      "conflicting metadata at the same version"
    );
  }
  record.layout.persist(db)?;
  let local = ShardTopology::load_cached(db)?;
  if let Some(local) = &local {
    ensure!(
      local.version != record.topology.version || local == &record.topology,
      "conflicting cached topology at the same version"
    );
  }
  if local.is_none_or(|local| local.version < record.topology.version) {
    record.topology.persist_cached(db)?;
  }
  let encoded = sonic_rs::to_vec(record)?;
  if path.exists() && std::fs::read(&path)? == encoded {
    return Ok(());
  }
  let temporary = db.join(format!(".metadata-bootstrap-{}.json", uuid::Uuid::now_v7()));
  use std::io::Write;
  let mut file = std::fs::OpenOptions::new()
    .write(true)
    .create_new(true)
    .open(&temporary)?;
  file.write_all(&encoded)?;
  file.sync_all()?;
  std::fs::rename(temporary, path).context("install metadata bootstrap cache")
}

pub(crate) async fn prepare_data_node(opt: &mut Opt) -> anyhow::Result<()> {
  if opt.metadata_nodes.is_empty() {
    return Ok(());
  }
  let cluster_id = opt
    .metadata_cluster
    .as_deref()
    .context("--metadata-cluster is required")?;
  ensure!(
    crate::sharding::valid_group_id(cluster_id),
    "invalid metadata cluster id"
  );
  let client = MetadataClient::new(&opt.metadata_nodes)?;
  let cache_path = opt.db.join(BOOTSTRAP_FILE);
  let expected_cluster = cluster_id.to_string();
  tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
    if cache_path.exists() {
      let cached: MetadataRecord = sonic_rs::from_slice(&std::fs::read(cache_path)?)?;
      cached.validate(&expected_cluster)?;
    }
    Ok(())
  })
  .await??;
  if opt.shard_layout.is_some() {
    return Ok(());
  }
  ensure!(
    opt.disable_sqlite_cache,
    "metadata bootstrap requires --disable-sqlite-cache"
  );
  let record = match client.get(cluster_id).await {
    Ok(Some(record)) => record,
    Ok(None) => {
      return Err(anyhow!(
        "unknown metadata cluster {cluster_id}; register it with --shard-layout first"
      ));
    }
    Err(error) => {
      let path = opt.db.join(BOOTSTRAP_FILE);
      let cached = tokio::task::spawn_blocking(move || -> anyhow::Result<MetadataRecord> {
        Ok(sonic_rs::from_slice(&std::fs::read(path)?)?)
      })
      .await?
      .with_context(|| format!("{error}; no valid local metadata cache"))?;
      cached.validate(cluster_id)?;
      tracing::warn!(%error, "using persisted metadata bootstrap cache");
      cached
    }
  };
  let db = opt.db.clone();
  let cached = record.clone();
  tokio::task::spawn_blocking(move || {
    std::fs::create_dir_all(&db)?;
    persist_bootstrap(&db, &cached)
  })
  .await??;
  record.settings.apply(opt);
  opt.shard_layout = Some(opt.db.join("shard-layout.json"));
  Ok(())
}

async fn publish_once(
  opt: &Opt,
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  client: &MetadataClient,
) -> anyhow::Result<()> {
  let layout = registry
    .layout()
    .context("metadata publication requires --shard-layout")?;
  let cluster_id = opt
    .metadata_cluster
    .as_deref()
    .context("missing metadata cluster id")?;
  let current = client.get(cluster_id).await?;
  let is_tasks_leader = registry.get(groups::TASKS).is_some_and(|tasks| {
    tasks
      .raft
      .metrics()
      .borrow_watched()
      .current_leader
      .as_ref()
      == Some(&opt.id)
  });
  if !is_tasks_leader {
    if let Some(record) = current {
      ensure!(
        record.layout == *layout,
        "metadata layout differs from the local layout"
      );
      let db = opt.db.clone();
      tokio::task::spawn_blocking(move || persist_bootstrap(&db, &record)).await??;
    }
    return Ok(());
  }
  let topology: ShardTopology = crate::sharding::admin::call_group_admin(
    registry,
    network,
    groups::TASKS,
    "get_topology",
    &sonic_rs::json!({}),
  )
  .await
  .map_err(anyhow::Error::msg)?;
  topology.validate(layout)?;
  let mut update = current
    .as_ref()
    .map(MetadataRecord::as_update)
    .unwrap_or_else(|| MetadataUpdate {
      expected_version: 0,
      layout: layout.clone(),
      topology: topology.clone(),
      settings: ShardSettings::from_opt(opt),
      config: BTreeMap::new(),
    });
  if current
    .as_ref()
    .is_some_and(|record| record.layout == *layout && record.topology == topology)
  {
    let db = opt.db.clone();
    if let Some(record) = current {
      tokio::task::spawn_blocking(move || persist_bootstrap(&db, &record)).await??;
    }
    return Ok(());
  }
  update.layout = layout.clone();
  update.topology = topology;
  let record = client.update(cluster_id, &update).await?;
  let db = opt.db.clone();
  tokio::task::spawn_blocking(move || persist_bootstrap(&db, &record)).await??;
  Ok(())
}

pub(crate) async fn run_publisher(
  opt: Opt,
  registry: GroupRegistry,
  network: Libp2pNetworkFactory,
  mut shutdown: ShutdownRx,
) {
  let client = match MetadataClient::new(&opt.metadata_nodes) {
    Ok(client) => client,
    Err(error) => {
      tracing::error!(%error, "invalid metadata publisher configuration");
      return;
    }
  };
  let mut tick = tokio::time::interval(Duration::from_secs(5));
  tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
  loop {
    tokio::select! {
      _ = shutdown.changed() => return,
      _ = tick.tick() => {}
    }
    tokio::select! {
      _ = shutdown.changed() => return,
      result = publish_once(&opt, &registry, &network, &client) => {
        if let Err(error) = result {
          tracing::warn!(%error, "metadata publication deferred; retrying next interval");
        }
      }
    }
  }
}

#[cfg(test)]
mod tests;
