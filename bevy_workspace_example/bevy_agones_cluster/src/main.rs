use std::{env, net::UdpSocket, time::Duration};

use anyhow::{Context, Result, bail, ensure};
use bevy_agones_cluster::{
  config::Config,
  server::{self, Bridge, ClusterEvent},
};
use tokio::sync::mpsc;

fn main() -> Result<()> {
  let arguments: Vec<String> = env::args().skip(1).collect();
  if arguments == ["--help"] {
    println!(
      "cluster-server [--local]\nDefault: Agones sidecar mode. --local: standalone room, \
       token=local."
    );
    return Ok(());
  }
  ensure!(
    arguments.is_empty() || arguments == ["--local"],
    "usage: cluster-server [--local]"
  );
  let config = Config::from_env(arguments == ["--local"])?;
  if !config.local && !cfg!(feature = "k8s") {
    bail!("rebuild with --features k8s, or use --local");
  }
  let socket = UdpSocket::bind(config.bind).context("bind game UDP socket")?;
  socket.set_nonblocking(true)?;
  println!(
    "listening={} mode={}",
    socket.local_addr()?,
    if config.local { "local" } else { "k8s" }
  );
  let runtime = tokio::runtime::Builder::new_multi_thread()
    .worker_threads(2)
    .enable_all()
    .build()?;
  let (events, updates) = mpsc::channel(16);
  let signal_events = events.clone();
  runtime.spawn(async move {
    if let Err(error) = shutdown_signal().await {
      let _ = signal_events
        .send(ClusterEvent::Fatal(error.to_string()))
        .await;
    } else {
      let _ = signal_events.send(ClusterEvent::Stop).await;
    }
  });
  let commands = if config.local {
    events.try_send(ClusterEvent::Allocated("local".to_owned()))?;
    None
  } else {
    #[cfg(feature = "k8s")]
    {
      let (sender, receiver) = mpsc::channel(8);
      runtime.spawn(async move {
        if let Err(error) = bevy_agones_cluster::cluster::run(receiver, events.clone()).await {
          let _ = events.send(ClusterEvent::Fatal(format!("{error:#}"))).await;
        }
      });
      Some(sender)
    }
    #[cfg(not(feature = "k8s"))]
    {
      bail!("k8s feature disabled");
    }
  };
  let exit = server::run(config, socket, Bridge::new(commands, updates));
  runtime.shutdown_timeout(Duration::from_secs(2));
  ensure!(!exit.is_error(), "game server exited with an error");
  Ok(())
}

async fn shutdown_signal() -> Result<()> {
  #[cfg(unix)]
  {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
      result = tokio::signal::ctrl_c() => result?,
      _ = terminate.recv() => {}
    }
  }
  #[cfg(not(unix))]
  tokio::signal::ctrl_c().await?;
  Ok(())
}
