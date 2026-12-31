use std::time::Duration;

use anyhow::anyhow;
use openraft::async_runtime::WatchReceiver;
use tokio::task::{JoinHandle, JoinSet};

use crate::{
  GroupHandle, GroupHandleMap, GroupId, groups,
  membership_guard::{self, MembershipGuardConfig},
  network::transport::Libp2pNetworkFactory,
  signal::{self, ShutdownRx, ShutdownTx},
  tasks::scheduler,
  typ::RaftMetrics,
};

#[derive(Clone)]
enum LeaderWork {
  TaskScheduler {
    network: Libp2pNetworkFactory,
    registry: crate::GroupRegistry,
  },
  MembershipGuard {
    network: Libp2pNetworkFactory,
    config: MembershipGuardConfig,
  },
}

impl LeaderWork {
  fn name(&self) -> &'static str {
    match self {
      Self::TaskScheduler { .. } => "task-scheduler",
      Self::MembershipGuard { .. } => "membership-guard",
    }
  }
}

struct RunningLeaderWork {
  group_id: GroupId,
  name: &'static str,
  stop_tx: ShutdownTx,
  handle: JoinHandle<anyhow::Result<()>>,
}

impl RunningLeaderWork {
  fn start(group_id: GroupId, group: GroupHandle, work: LeaderWork, interval: Duration) -> Self {
    let name = work.name();
    let (stop_tx, stop_rx) = signal::channel();
    let task_group_id = group_id.clone();
    let handle = tokio::spawn(async move {
      match work {
        LeaderWork::TaskScheduler { network, registry } => {
          let _ = group;
          scheduler::run_task_scheduler(task_group_id, network, registry, interval, stop_rx).await
        }
        LeaderWork::MembershipGuard { network, config } => {
          membership_guard::run_membership_guard(
            task_group_id,
            group.raft,
            network,
            config,
            group.membership_fence,
            stop_rx,
          )
          .await
        }
      }
    });

    Self {
      group_id,
      name,
      stop_tx,
      handle,
    }
  }

  async fn stop(self) -> anyhow::Result<()> {
    let _ = self.stop_tx.send(());
    match self.handle.await {
      Ok(result) => result,
      Err(err) => Err(anyhow!(
        "leader work task failed: group={}, work={}, error={err}",
        self.group_id,
        self.name
      )),
    }
  }
}

pub async fn run_leader_controller(
  groups: GroupHandleMap,
  network: Libp2pNetworkFactory,
  registry: crate::GroupRegistry,
  membership_guard_config: Option<MembershipGuardConfig>,
  tick_interval: Duration,
  mut shutdown_rx: ShutdownRx,
) -> anyhow::Result<()> {
  if groups.is_empty() {
    return Err(anyhow!(
      "leader controller requires at least one openraft group"
    ));
  }

  let mut group_tasks = JoinSet::new();
  for (group_id, group) in groups {
    let works = leader_works_for_group(
      &group_id,
      &network,
      &registry,
      membership_guard_config.as_ref(),
    );
    group_tasks.spawn(run_group_leader_controller(
      group_id,
      group,
      works,
      tick_interval,
      shutdown_rx.clone(),
    ));
  }

  loop {
    tokio::select! {
      _ = shutdown_rx.changed() => {
        tracing::info!("stopping openraft leader controller");
        break;
      }
      joined = group_tasks.join_next(), if !group_tasks.is_empty() || registry.layout().is_none() => {
        let Some(joined) = joined else {
          return Ok(());
        };
        match joined {
          Ok(Ok(())) => {}
          Ok(Err(err)) => return Err(err),
          Err(err) => return Err(anyhow!("openraft leader controller group task failed: {err}")),
        }
      }
    }
  }

  let mut errors = Vec::new();
  while let Some(joined) = group_tasks.join_next().await {
    match joined {
      Ok(Ok(())) => {}
      Ok(Err(err)) => errors.push(err),
      Err(err) => errors.push(anyhow!(
        "openraft leader controller group task failed: {err}"
      )),
    }
  }

  match errors.len() {
    0 => Ok(()),
    1 => Err(errors.remove(0)),
    _ => {
      let mut message = String::new();
      use std::fmt::Write as _;
      let _ = writeln!(
        &mut message,
        "openraft leader controller encountered {} errors:",
        errors.len()
      );
      for err in errors {
        let _ = writeln!(&mut message, "  {err}");
      }
      Err(anyhow!(message))
    }
  }
}

fn leader_works_for_group(
  group_id: &str,
  network: &Libp2pNetworkFactory,
  registry: &crate::GroupRegistry,
  membership_guard_config: Option<&MembershipGuardConfig>,
) -> Vec<LeaderWork> {
  let mut works = Vec::new();

  if let Some(config) = membership_guard_config {
    works.push(LeaderWork::MembershipGuard {
      network: network.clone(),
      config: config.clone(),
    });
  }

  if group_id == groups::TASKS {
    works.push(LeaderWork::TaskScheduler {
      network: network.clone(),
      registry: registry.clone(),
    });
  }

  works
}

async fn run_group_leader_controller(
  group_id: GroupId,
  group: GroupHandle,
  works: Vec<LeaderWork>,
  tick_interval: Duration,
  mut shutdown_rx: ShutdownRx,
) -> anyhow::Result<()> {
  let mut metrics_rx = group.raft.metrics();
  let mut running: Vec<RunningLeaderWork> = Vec::new();

  let metrics = metrics_rx.borrow_watched().clone();
  apply_group_role(
    &group_id,
    &group,
    &metrics,
    &works,
    &mut running,
    tick_interval,
  )
  .await?;

  loop {
    tokio::select! {
      _ = shutdown_rx.changed() => {
        stop_running_works(running).await?;
        return Ok(());
      }
      changed = metrics_rx.changed() => {
        if changed.is_err() {
          stop_running_works(running).await?;
          tracing::info!(
            group = %group_id,
            "raft metrics stream closed; stopping leader controller for removed group"
          );
          return Ok(());
        }

        let metrics = metrics_rx.borrow_watched().clone();
        apply_group_role(&group_id, &group, &metrics, &works, &mut running, tick_interval).await?;
      }
    }
  }
}

async fn apply_group_role(
  group_id: &str,
  group: &GroupHandle,
  metrics: &RaftMetrics,
  works: &[LeaderWork],
  running: &mut Vec<RunningLeaderWork>,
  tick_interval: Duration,
) -> anyhow::Result<()> {
  if metrics.state.is_leader() {
    if running.is_empty() {
      for work in works {
        tracing::info!(
          group = %group_id,
          node_id = %metrics.id,
          term = metrics.current_term,
          work = work.name(),
          "starting leader work"
        );
        running.push(RunningLeaderWork::start(
          group_id.to_string(),
          group.clone(),
          work.clone(),
          tick_interval,
        ));
      }
    }
    return Ok(());
  }

  if !running.is_empty() {
    tracing::info!(
      group = %group_id,
      node_id = %metrics.id,
      term = metrics.current_term,
      state = ?metrics.state,
      "stopping leader work after role change"
    );
    stop_running_works(std::mem::take(running)).await?;
  }

  Ok(())
}

async fn stop_running_works(running: Vec<RunningLeaderWork>) -> anyhow::Result<()> {
  let mut errors = Vec::new();
  for running_work in running {
    if let Err(err) = running_work.stop().await {
      errors.push(err);
    }
  }

  match errors.len() {
    0 => Ok(()),
    1 => Err(errors.remove(0)),
    _ => Err(anyhow!("stopping leader works failed: {errors:?}")),
  }
}
