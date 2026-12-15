use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::{sync::mpsc, time};

use crate::{
  SESSION_TOKEN_ANNOTATION,
  server::{ClusterCommand, ClusterEvent},
};

pub async fn run(
  mut commands: mpsc::Receiver<ClusterCommand>,
  updates: mpsc::Sender<ClusterEvent>,
) -> Result<()> {
  let mut sdk = agones::Sdk::new_with_host(None, None, Some(Duration::from_secs(10)))
    .await
    .context("connect to Agones SDK sidecar")?;
  let initial = time::timeout(Duration::from_secs(5), sdk.get_gameserver()).await??;
  let state = initial
    .status
    .as_ref()
    .map(|status| status.state.as_str())
    .unwrap_or_default();
  if !matches!(state, "Allocated" | "Reserved" | "Shutdown" | "Unhealthy") {
    time::timeout(Duration::from_secs(5), sdk.ready()).await??;
  }
  let health = sdk.health_check();
  let mut poll = time::interval(Duration::from_secs(1));
  poll.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
  let mut previous_state = String::new();
  loop {
    tokio::select! {
      command = commands.recv() => match command {
        Some(ClusterCommand::Health) => {
          time::timeout(Duration::from_secs(5), health.send(())).await??;
        }
        Some(ClusterCommand::Shutdown) => {
          time::timeout(Duration::from_secs(5), sdk.shutdown()).await??;
          updates.send(ClusterEvent::ShutdownComplete).await?;
          return Ok(());
        }
        None => return Ok(()),
      },
      _ = poll.tick() => {
        let gameserver = time::timeout(Duration::from_secs(5), sdk.get_gameserver()).await??;
        let status = gameserver.status.context("Agones GameServer has no status")?;
        if status.state == previous_state {
          continue;
        }
        eprintln!("agones state={}", status.state);
        match status.state.as_str() {
          "Allocated" => {
            let token = gameserver.object_meta
              .and_then(|metadata| metadata.annotations.get(SESSION_TOKEN_ANNOTATION).cloned())
              .filter(|token| !token.is_empty())
              .context("allocated room is missing its session token annotation")?;
            updates.send(ClusterEvent::Allocated(token)).await?;
          }
          "Shutdown" => updates.send(ClusterEvent::Stop).await?,
          "Unhealthy" => bail!("Agones marked this GameServer unhealthy"),
          _ => {}
        }
        previous_state = status.state;
      }
    }
  }
}
