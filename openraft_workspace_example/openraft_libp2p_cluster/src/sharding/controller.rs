use std::{
  collections::{BTreeMap, BTreeSet, HashMap},
  time::{Duration, Instant},
};

use futures::StreamExt;
use openraft::async_runtime::WatchReceiver;

use super::{
  LocalGroupSpec, MigrationKind, MigrationTask, ShardTopology, TopologyGroup,
  admin::{
    CompleteMigrationRequest, CutoverRangeRequest, CutoverRangeResponse, MigrateMembershipRequest,
    MigrateMembershipResponse, PingResponse, SplitPointRequest, SplitPointResponse,
    build_move_task, build_split_migration_with_mid, call_group_admin, candidate_nodes,
    cas_topology, now_unix_ms, read_topology_for_tasks_group,
  },
  routing::refresh_topology_from_remote,
};
use crate::{
  GroupId, GroupRegistry, NodeId,
  app::{self, Opt},
  groups,
  network::{
    coordination::MembershipView,
    rpc::{RaftRpcOp, RaftRpcRequest},
    transport::Libp2pNetworkFactory,
  },
  signal::ShutdownRx,
};

const SUPERVISOR_TICK_MS: u64 = 300;
const REMOVAL_GRACE_SECS: u64 = 5;
const CUTOVER_ATTEMPTS: usize = 12;
const MIGRATE_MEMBERSHIP_DEADLINE_SECS: u64 = 90;
const TARGET_READY_TIMEOUT_SECS: u64 = 45;

#[derive(Default)]
struct NodeHealth {
  unavailable_since: BTreeMap<NodeId, Instant>,
  alive: BTreeSet<NodeId>,
  last_check: Option<Instant>,
}

pub(crate) async fn run_shard_supervisor(
  opt: Opt,
  registry: GroupRegistry,
  network: Libp2pNetworkFactory,
  mut shutdown_rx: ShutdownRx,
) {
  if registry.layout().is_none() {
    return;
  }
  let local_node_id = opt.id.clone();
  let mut last_persisted_version = ShardTopology::load_cached(&opt.db)
    .ok()
    .flatten()
    .map(|t| t.version)
    .unwrap_or(0);
  let mut removal_since: HashMap<GroupId, Instant> = HashMap::new();
  let mut last_init_attempt: HashMap<GroupId, Instant> = HashMap::new();
  let migration_lock = std::sync::Arc::new(tokio::sync::Mutex::new(NodeHealth::default()));
  let mut tick = tokio::time::interval(Duration::from_millis(SUPERVISOR_TICK_MS));
  tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
  let mut tick_count: u64 = 0;

  loop {
    tokio::select! {
      _ = shutdown_rx.changed() => {
        return;
      }
      _ = tick.tick() => {}
    }
    tick_count = tick_count.wrapping_add(1);

    if let Some(tasks_handle) = registry.get(groups::TASKS)
      && let Ok(topology) = read_topology_for_tasks_group(&registry, &tasks_handle.kv_data).await
    {
      registry.set_shard_topology(topology);
    }
    if tick_count % 2 == 1 {
      refresh_topology_from_remote(&registry, &network).await;
    }

    let Some(topology) = registry.shard_topology() else {
      continue;
    };
    let Some(layout) = registry.layout() else {
      continue;
    };
    if topology.validate(layout).is_ok() && topology.version > last_persisted_version {
      if let Err(err) = topology.persist_cached(&opt.db) {
        tracing::warn!(%err, "persist shard topology cache failed");
      } else {
        last_persisted_version = topology.version;
      }
    }

    reconcile_local_groups(
      &opt,
      &registry,
      &network,
      &topology,
      &local_node_id,
      &mut removal_since,
      &mut last_init_attempt,
    )
    .await;

    let is_tasks_leader = registry.get(groups::TASKS).is_some_and(|handle| {
      MembershipView::from_metrics(&handle.raft.metrics().borrow_watched()).is_local_leader()
    });
    if is_tasks_leader {
      let Ok(guard) = migration_lock.clone().try_lock_owned() else {
        continue;
      };
      let opt_c = opt.clone();
      let registry_c = registry.clone();
      let network_c = network.clone();
      tokio::spawn(async move {
        let mut health = guard;
        run_tasks_leader_shard_work(&opt_c, &registry_c, &network_c, &mut health).await;
      });
    } else if let Ok(mut health) = migration_lock.try_lock() {
      *health = NodeHealth::default();
    }
  }
}

async fn reconcile_local_groups(
  opt: &Opt,
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  topology: &ShardTopology,
  local_node_id: &NodeId,
  removal_since: &mut HashMap<GroupId, Instant>,
  last_init_attempt: &mut HashMap<GroupId, Instant>,
) {
  if registry.layout().is_none() {
    return;
  }
  let desired: BTreeMap<GroupId, LocalGroupSpec> = topology.local_group_specs(local_node_id);
  let desired_ids: BTreeSet<GroupId> = desired.keys().cloned().collect();

  for (group_id, spec) in &desired {
    if registry.get(group_id).is_none() {
      match app::start_single_openraft_group(
        opt,
        local_node_id.clone(),
        &opt.db,
        network.clone(),
        group_id,
      )
      .await
      {
        Ok(handle) => {
          tracing::info!(group = %group_id, "started dynamically assigned shard group");
          registry.upsert_group(group_id.clone(), handle);
        }
        Err(err) => {
          tracing::warn!(group = %group_id, %err, "start dynamic shard group failed");
          continue;
        }
      }
    }

    let is_unregistered_split_target =
      spec.bootstrap_split_target && !topology.groups.contains_key(group_id);
    if is_unregistered_split_target
      && let Some(handle) = registry.get(group_id)
      && !handle.raft.is_initialized().await.unwrap_or(false)
    {
      let should_try = last_init_attempt
        .get(group_id)
        .is_none_or(|last| last.elapsed() >= Duration::from_secs(1));
      if should_try {
        last_init_attempt.insert(group_id.clone(), Instant::now());
        match handle.raft.initialize(spec.replicas.clone()).await {
          Ok(()) => {
            tracing::info!(group = %group_id, "initialized dynamic shard replica set");
          }
          Err(err)
            if matches!(
              err.api_error(),
              Some(openraft::error::InitializeError::NotAllowed(_))
            ) => {}
          Err(err) => {
            tracing::debug!(group = %group_id, ?err, "dynamic shard initialize retry pending");
          }
        }
      }
    }
  }

  if let Some(local_groups) = registry.all() {
    for (group_id, handle) in local_groups.iter() {
      if desired_ids.contains(group_id) || group_id == groups::TASKS {
        if removal_since.remove(group_id).is_some() {
          handle.raft.runtime_config().elect(true);
        }
        continue;
      }
      handle.raft.runtime_config().elect(false);
      let since = removal_since
        .entry(group_id.clone())
        .or_insert(Instant::now());
      if since.elapsed() < Duration::from_secs(REMOVAL_GRACE_SECS) {
        continue;
      }
      let placed_elsewhere = topology
        .groups
        .get(group_id)
        .is_some_and(|tg| !tg.replicas.contains_key(local_node_id));
      let is_voter = MembershipView::from_metrics(&handle.raft.metrics().borrow_watched())
        .is_voter(local_node_id);
      if is_voter && !placed_elsewhere && !topology.retired_groups.contains(group_id) {
        continue;
      }
      tracing::info!(
        group = %group_id,
        "shutting down local replica no longer in desired shard placement"
      );
      let _ = handle.raft.shutdown().await;
      registry.remove_group(group_id);
      removal_since.remove(group_id);
      last_init_attempt.remove(group_id);
    }
  }
}

async fn run_tasks_leader_shard_work(
  opt: &Opt,
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  health: &mut NodeHealth,
) {
  let Some(tasks_handle) = registry.get(groups::TASKS) else {
    return;
  };
  if !MembershipView::from_metrics(&tasks_handle.raft.metrics().borrow_watched()).is_local_leader()
  {
    return;
  }
  let topology = match read_topology_for_tasks_group(registry, &tasks_handle.kv_data).await {
    Ok(topology) => topology,
    Err(err) => {
      tracing::debug!(%err, "read tasks topology failed");
      return;
    }
  };
  registry.set_shard_topology(topology.clone());

  if let Some(cleanup) = topology.pending_cleanup.first() {
    if let Err(err) = execute_cleanup(registry, network, cleanup).await {
      tracing::warn!(migration = %cleanup.id, %err, "split cleanup will retry");
    }
    return;
  }

  if let Some(migration) = topology.migrations.first().cloned() {
    if let Err(err) = execute_migration(registry, network, &migration).await {
      tracing::warn!(
        migration = %migration.id,
        error = %err,
        "shard migration attempt failed; will retry"
      );
    }
    return;
  }

  let mut eligible_nodes = registry
    .layout()
    .map(|layout| layout.nodes())
    .unwrap_or_default();
  if let Some(layout) = registry.layout() {
    let discovered = network
      .discovered_shard_nodes(
        &layout.discovery_id(),
        Duration::from_millis(opt.shard_node_stability_ms),
      )
      .await;
    eligible_nodes.extend(discovered.clone());
    let mut nodes = candidate_nodes(registry, &topology);
    nodes.extend(discovered);
    let mut next = topology.clone();
    if super::placement::append_nodes(&mut next, &nodes) {
      if let Err(err) = cas_topology(registry, network, 4, move |current| {
        let mut next = current.clone();
        super::placement::append_nodes(&mut next, &nodes);
        Ok(next)
      })
      .await
      {
        tracing::debug!(%err, "discovered shard nodes will be registered again");
      }
      return;
    }
  }

  let now_ms = now_unix_ms();
  if now_ms.saturating_sub(topology.last_migration_unix_ms) < opt.shard_migration_cooldown_ms {
    return;
  }

  if !opt.disable_shard_auto_balance {
    let all_nodes = candidate_nodes(registry, &topology);
    if health
      .last_check
      .is_none_or(|last| last.elapsed() >= Duration::from_secs(2))
    {
      let checks = futures::stream::iter(all_nodes.keys().cloned().map(|node_id| async move {
        let alive = is_node_alive(network, &node_id, &opt.id).await;
        (node_id, alive)
      }))
      .buffer_unordered(16)
      .collect::<Vec<_>>()
      .await;
      health.alive.clear();
      for (node_id, alive) in checks {
        if alive {
          health.unavailable_since.remove(&node_id);
          health.alive.insert(node_id);
        } else {
          health
            .unavailable_since
            .entry(node_id)
            .or_insert_with(Instant::now);
        }
      }
      health.last_check = Some(Instant::now());
    }
    let unavailable: BTreeSet<_> = health
      .unavailable_since
      .iter()
      .filter(|(_, since)| since.elapsed() >= Duration::from_millis(opt.shard_failure_grace_ms))
      .map(|(node, _)| node.clone())
      .collect();
    let available = eligible_nodes
      .iter()
      .filter(|(node, _)| health.alive.contains(*node))
      .map(|(node, address)| (node.clone(), address.clone()))
      .collect();
    if let Some((group_id, targets)) = repair_candidates(&topology, &available, &unavailable)
      .into_iter()
      .next()
    {
      if let Err(err) = commit_proposed_migration(registry, network, move |current| {
        build_move_task(registry, current, &group_id, &targets)
      })
      .await
      {
        tracing::debug!(%err, "shard replica repair will retry");
      }
      return;
    }
  }

  if let Some((group_id, mid_key)) = propose_auto_split(opt, registry, network, &topology).await {
    let candidates = eligible_nodes.clone();
    let checks = candidates.into_iter().map(|(node_id, node)| async move {
      is_node_alive(network, &node_id, &opt.id)
        .await
        .then_some((node_id, node))
    });
    let candidates: BTreeMap<_, _> = futures::future::join_all(checks)
      .await
      .into_iter()
      .flatten()
      .collect();
    if candidates.len() < topology.groups[&group_id].replicas.len() {
      return;
    }
    let result = commit_proposed_migration(registry, network, move |cur| {
      let collection = &cur
        .groups
        .get(&group_id)
        .ok_or("split source no longer exists")?
        .collection;
      if collection_limit_reached(cur, collection, opt.shard_max_groups_per_collection) {
        return Err("automatic split group limit reached".into());
      }
      build_split_migration_with_mid(cur, &group_id, mid_key.clone(), None, &candidates)
    })
    .await;
    if let Err(err) = result {
      tracing::debug!(%err, "auto-split proposal did not commit");
    }
    return;
  }

  if !opt.disable_shard_auto_balance
    && let Some((group_id, target_nodes)) = propose_auto_balance(
      registry,
      network,
      &topology,
      &opt.id,
      &eligible_nodes,
      &health.alive,
    )
    .await
  {
    let result = commit_proposed_migration(registry, network, move |cur| {
      build_move_task(registry, cur, &group_id, &target_nodes)
    })
    .await;
    if let Err(err) = result {
      tracing::debug!(%err, "auto-balance proposal did not commit");
    }
  }
}

fn tasks_still_leader(registry: &GroupRegistry) -> bool {
  registry.get(groups::TASKS).is_some_and(|handle| {
    MembershipView::from_metrics(&handle.raft.metrics().borrow_watched()).is_local_leader()
  })
}

async fn commit_proposed_migration<F>(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  build_task: F,
) -> Result<(), String>
where
  F: Fn(&ShardTopology) -> Result<MigrationTask, String>,
{
  let layout = registry
    .layout()
    .cloned()
    .ok_or_else(|| "missing shard layout".to_string())?;
  cas_topology(registry, network, 6, |cur| {
    if !cur.migrations.is_empty() || !cur.pending_cleanup.is_empty() {
      return Err("another migration is already pending".to_string());
    }
    let task = build_task(cur)?;
    let mut next = cur.clone();
    next.next_group_seq = super::admin::seq_after_migration(cur, &task)
      .max(cur.next_group_seq.max(1).saturating_add(1));
    next.migrations.push(task);
    next
      .validate(&layout)
      .map_err(|err| format!("proposed migration invalid: {err}"))?;
    Ok(next)
  })
  .await?;

  if let Some(topology) = registry.shard_topology()
    && let Some(pending) = topology.migrations.first().cloned()
  {
    execute_migration(registry, network, &pending).await?;
  }
  Ok(())
}

async fn propose_auto_split(
  opt: &Opt,
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  topology: &ShardTopology,
) -> Option<(GroupId, String)> {
  if (opt.shard_split_keys == 0 && opt.shard_split_bytes == 0) || !topology.migrations.is_empty() {
    return None;
  }
  let mut largest = None;
  let mut largest_pressure = 0u128;
  for (group_id, tg) in &topology.groups {
    if group_id == groups::TASKS || tg.collection == groups::TASKS {
      continue;
    }
    if collection_limit_reached(
      topology,
      &tg.collection,
      opt.shard_max_groups_per_collection,
    ) {
      continue;
    }
    let Ok(stats) = call_group_admin::<SplitPointResponse>(
      registry,
      network,
      group_id,
      "split_point",
      &SplitPointRequest {
        start: tg.start.clone(),
        end: tg.end.clone(),
        by_bytes: opt.shard_split_bytes > 0,
      },
    )
    .await
    else {
      continue;
    };
    let pressure = split_pressure(&stats, opt.shard_split_keys, opt.shard_split_bytes);
    if pressure == 0 || pressure <= largest_pressure {
      continue;
    }
    if let Some(mid_key) = stats.split_key {
      largest_pressure = pressure;
      largest = Some((group_id.clone(), mid_key));
    }
  }
  largest
}

fn collection_limit_reached(topology: &ShardTopology, collection: &str, limit: usize) -> bool {
  limit > 0
    && topology
      .groups
      .values()
      .filter(|group| group.collection == collection)
      .take(limit)
      .count()
      >= limit
}

fn split_pressure(stats: &SplitPointResponse, keys: u64, bytes: u64) -> u128 {
  [(stats.count, keys), (stats.bytes, bytes)]
    .into_iter()
    .filter(|(size, limit)| *limit > 0 && size >= limit)
    .map(|(size, limit)| u128::from(size) * 1_000_000 / u128::from(limit))
    .max()
    .unwrap_or(0)
}

async fn propose_auto_balance(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  topology: &ShardTopology,
  local_node_id: &NodeId,
  all_nodes: &BTreeMap<NodeId, openraft::BasicNode>,
  alive: &BTreeSet<NodeId>,
) -> Option<(GroupId, Vec<NodeId>)> {
  if !topology.migrations.is_empty() {
    return None;
  }
  if all_nodes.len() < 2 {
    return None;
  }

  let mut alive_nodes = BTreeMap::new();
  for (group_id, target_nodes) in balance_candidates(topology, all_nodes) {
    if topology.groups[&group_id]
      .replicas
      .keys()
      .any(|node| !alive.contains(node))
    {
      continue;
    }
    let target = target_nodes
      .iter()
      .find(|node| !topology.groups[&group_id].replicas.contains_key(*node))?;
    let alive = match alive_nodes.get(target) {
      Some(alive) => *alive,
      None => {
        let alive = is_node_alive(network, target, local_node_id).await;
        alive_nodes.insert(target.clone(), alive);
        alive
      }
    };
    if alive && build_move_task(registry, topology, &group_id, &target_nodes).is_ok() {
      return Some((group_id, target_nodes));
    }
  }
  None
}

pub(super) fn balance_candidates(
  topology: &ShardTopology,
  all_nodes: &BTreeMap<NodeId, openraft::BasicNode>,
) -> Vec<(GroupId, Vec<NodeId>)> {
  let mut load: BTreeMap<NodeId, i128> = all_nodes.keys().map(|nid| (nid.clone(), 0)).collect();
  let mut collection_load: BTreeMap<(&str, &NodeId), i128> = BTreeMap::new();
  for (group_id, tg) in &topology.groups {
    if group_id == groups::TASKS || tg.collection == groups::TASKS {
      continue;
    }
    for nid in tg.replicas.keys() {
      *load.entry(nid.clone()).or_default() += 1;
      *collection_load.entry((&tg.collection, nid)).or_default() += 1;
    }
  }
  let mut candidates = Vec::new();
  let mut ranked_nodes = all_nodes.clone();
  ranked_nodes.extend(topology.placement_nodes.iter().cloned());
  for group in topology.groups.values() {
    ranked_nodes.extend(group.replicas.clone());
  }
  for (group_id, tg) in &topology.groups {
    if tg.collection == groups::TASKS {
      continue;
    }
    let ranks: BTreeMap<_, _> = super::placement::replica_order(topology, group_id, &ranked_nodes)
      .into_iter()
      .enumerate()
      .map(|(rank, node)| (node, rank as i128))
      .collect();
    for source_nid in tg.replicas.keys() {
      for target_nid in all_nodes
        .keys()
        .filter(|node| !tg.replicas.contains_key(*node))
      {
        let global_delta = load[target_nid] - load[source_nid] + 1;
        let hash_delta = ranks[target_nid] - ranks[source_nid];
        let collection_delta = collection_load
          .get(&(tg.collection.as_str(), target_nid))
          .copied()
          .unwrap_or(0)
          - collection_load[&(tg.collection.as_str(), source_nid)]
          + 1;
        if collection_delta > 0
          || (collection_delta == 0 && global_delta > 0)
          || (collection_delta == 0 && global_delta == 0 && hash_delta >= 0)
        {
          continue;
        }
        let mut target_nodes: Vec<NodeId> = tg
          .replicas
          .keys()
          .filter(|nid| *nid != source_nid)
          .cloned()
          .collect();
        target_nodes.push(target_nid.clone());
        candidates.push((
          collection_delta,
          global_delta,
          hash_delta,
          group_id.clone(),
          target_nodes,
        ));
      }
    }
  }
  candidates.sort();
  candidates
    .into_iter()
    .map(|(_, _, _, group, nodes)| (group, nodes))
    .collect()
}

pub(super) fn repair_candidates(
  topology: &ShardTopology,
  available: &BTreeMap<NodeId, openraft::BasicNode>,
  unavailable: &BTreeSet<NodeId>,
) -> Vec<(GroupId, Vec<NodeId>)> {
  let mut repairs = Vec::new();
  for (group_id, group) in &topology.groups {
    if group.collection == groups::TASKS {
      continue;
    }
    let healthy = group
      .replicas
      .keys()
      .filter(|node| available.contains_key(*node))
      .count();
    if healthy < group.replicas.len() / 2 + 1 {
      continue;
    }
    let Some(failed) = group
      .replicas
      .keys()
      .find(|node| unavailable.contains(*node))
    else {
      continue;
    };
    let targets = available
      .iter()
      .filter(|(node, _)| !group.replicas.contains_key(*node))
      .map(|(node, address)| (node.clone(), address.clone()))
      .collect();
    let selected = super::admin::select_split_target_replicas(
      &targets,
      topology,
      &group.collection,
      group_id,
      1,
    );
    if let Some(target) = selected.into_keys().next() {
      let mut replicas: Vec<_> = group
        .replicas
        .keys()
        .filter(|node| *node != failed)
        .cloned()
        .collect();
      replicas.push(target);
      repairs.push((group_id.clone(), replicas));
    }
  }
  repairs
}

async fn is_node_alive(
  network: &Libp2pNetworkFactory,
  target: &NodeId,
  local_node_id: &NodeId,
) -> bool {
  if target == local_node_id {
    return true;
  }
  tokio::time::timeout(
    Duration::from_secs(2),
    network.request(
      target.clone(),
      RaftRpcRequest {
        group_id: groups::TASKS.to_string(),
        op: RaftRpcOp::GetMetrics,
      },
    ),
  )
  .await
  .is_ok_and(|result| result.is_ok())
}

async fn execute_migration(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  migration: &MigrationTask,
) -> Result<(), String> {
  if !tasks_still_leader(registry) {
    return Ok(());
  }
  match migration.kind {
    MigrationKind::Split | MigrationKind::Merge => {
      execute_range_migration(registry, network, migration).await?
    }
    MigrationKind::Move => execute_move(registry, network, migration).await?,
  }
  Ok(())
}

async fn execute_range_migration(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  migration: &MigrationTask,
) -> Result<(), String> {
  let ready_deadline = Instant::now() + Duration::from_secs(TARGET_READY_TIMEOUT_SECS);
  loop {
    if !tasks_still_leader(registry) {
      return Ok(());
    }
    if call_group_admin::<PingResponse>(
      registry,
      network,
      &migration.target_group,
      "ping",
      &serde_json::json!({}),
    )
    .await
    .is_ok()
    {
      break;
    }
    if Instant::now() >= ready_deadline {
      return Err(format!(
        "target group {} did not become ready within {TARGET_READY_TIMEOUT_SECS}s",
        migration.target_group
      ));
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
  }

  let cutover_req = CutoverRangeRequest {
    fence_id: migration.id.clone(),
    target_group: migration.target_group.clone(),
    start: migration.start.clone(),
    end: migration.end.clone(),
  };
  let mut last_err = String::new();
  let mut cutover_done = false;
  for _ in 0 .. CUTOVER_ATTEMPTS {
    if !tasks_still_leader(registry) {
      return Ok(());
    }
    match call_group_admin::<CutoverRangeResponse>(
      registry,
      network,
      &migration.source_group,
      "cutover_range",
      &cutover_req,
    )
    .await
    {
      Ok(_) => {
        cutover_done = true;
        break;
      }
      Err(err) => {
        last_err = err;
        tokio::time::sleep(Duration::from_millis(250)).await;
      }
    }
  }
  if !cutover_done {
    return Err(format!("cutover_range failed: {last_err}"));
  }

  let layout = registry
    .layout()
    .cloned()
    .ok_or_else(|| "missing shard layout".to_string())?;
  let migration_c = migration.clone();
  let migration_id = migration.id.clone();
  cas_topology(registry, network, 10, move |cur| {
    let mut next = cur.clone();
    if next.migrations.iter().any(|m| m.id == migration_id) {
      if matches!(migration_c.kind, MigrationKind::Merge) {
        super::merge::commit_merge(&mut next, &migration_c)?;
      } else {
        let Some(source) = next.groups.get_mut(&migration_c.source_group) else {
          return Err(format!(
            "source group {} missing from topology",
            migration_c.source_group
          ));
        };
        source.end = migration_c.start.clone();
        next.groups.insert(
          migration_c.target_group.clone(),
          TopologyGroup {
            collection: migration_c.collection.clone(),
            start: migration_c.start.clone(),
            end: migration_c.end.clone(),
            replicas: migration_c.target_replicas.clone(),
          },
        );
      }
      next.migrations.retain(|m| m.id != migration_id);
      next.pending_cleanup.push(migration_c.clone());
      next.last_migration_unix_ms = now_unix_ms();
      next
        .validate(&layout)
        .map_err(|err| format!("post-migration topology invalid: {err}"))?;
    }
    Ok(next)
  })
  .await?;

  execute_cleanup(registry, network, migration).await?;
  Ok(())
}

async fn execute_cleanup(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  migration: &MigrationTask,
) -> Result<(), String> {
  let _: PingResponse = call_group_admin(
    registry,
    network,
    &migration.target_group,
    "activate_import",
    &CompleteMigrationRequest {
      id: migration.id.clone(),
    },
  )
  .await?;
  let _: PingResponse = call_group_admin(
    registry,
    network,
    &migration.source_group,
    "complete_migration",
    &CompleteMigrationRequest {
      id: migration.id.clone(),
    },
  )
  .await?;
  cas_topology(registry, network, 10, |current| {
    let mut next = current.clone();
    next.pending_cleanup.retain(|task| task.id != migration.id);
    Ok(next)
  })
  .await?;
  Ok(())
}

async fn execute_move(
  registry: &GroupRegistry,
  network: &Libp2pNetworkFactory,
  migration: &MigrationTask,
) -> Result<(), String> {
  let target_replicas = migration.target_replicas.clone();
  let deadline = Instant::now() + Duration::from_secs(MIGRATE_MEMBERSHIP_DEADLINE_SECS);
  let mut last_err = String::new();
  let mut membership_done = false;
  while Instant::now() < deadline {
    if !tasks_still_leader(registry) {
      return Ok(());
    }
    match call_group_admin::<MigrateMembershipResponse>(
      registry,
      network,
      &migration.source_group,
      "migrate_membership",
      &MigrateMembershipRequest {
        target_replicas: target_replicas.clone(),
      },
    )
    .await
    {
      Ok(resp) if resp.ok => {
        membership_done = true;
        break;
      }
      Ok(resp) => {
        last_err = format!("migrate_membership returned ok=false: {:?}", resp.voters);
      }
      Err(err) => {
        last_err = err;
      }
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
  }
  if !membership_done {
    return Err(format!("migrate_membership did not finish: {last_err}"));
  }

  let layout = registry
    .layout()
    .cloned()
    .ok_or_else(|| "missing shard layout".to_string())?;
  let migration_c = migration.clone();
  let migration_id = migration.id.clone();
  cas_topology(registry, network, 10, move |cur| {
    let mut next = cur.clone();
    if next.migrations.iter().any(|m| m.id == migration_id) {
      let Some(group) = next.groups.get_mut(&migration_c.source_group) else {
        return Err(format!(
          "group {} missing from topology",
          migration_c.source_group
        ));
      };
      group.replicas = migration_c.target_replicas.clone();
      next.migrations.retain(|m| m.id != migration_id);
      next.last_migration_unix_ms = now_unix_ms();
      next
        .validate(&layout)
        .map_err(|err| format!("post-move topology invalid: {err}"))?;
    }
    Ok(next)
  })
  .await?;
  Ok(())
}

#[cfg(test)]
mod capacity_tests {
  use super::*;

  #[test]
  fn collection_limits_are_optional_and_allow_more_than_64_groups() {
    let mut topology = ShardTopology::from_layout(&crate::sharding::ShardLayout {
      groups: BTreeMap::new(),
    });
    assert!(!collection_limit_reached(&topology, "users", 1));
    for index in 0 .. 128 {
      topology.groups.insert(
        format!("users-{index}"),
        TopologyGroup {
          collection: "users".into(),
          start: None,
          end: None,
          replicas: BTreeMap::new(),
        },
      );
    }
    for limit in [0, 129, 1024, usize::MAX] {
      assert!(!collection_limit_reached(&topology, "users", limit));
    }
    for limit in [1, 64, 128] {
      assert!(collection_limit_reached(&topology, "users", limit));
    }
    assert!(!collection_limit_reached(&topology, "orders", 1));
  }

  #[test]
  fn split_triggers_on_byte_boundary_or_explicit_key_limit() {
    let mut stats = SplitPointResponse {
      count: 2,
      bytes: 511,
      split_key: Some("b".into()),
    };
    assert_eq!(split_pressure(&stats, 0, 512), 0);
    stats.bytes = 512;
    assert_eq!(split_pressure(&stats, 0, 512), 1_000_000);
    assert_eq!(split_pressure(&stats, 0, 0), 0);
    stats.bytes = 1;
    assert_eq!(split_pressure(&stats, 2, 512), 1_000_000);
  }
}
