use std::{
  env, fs,
  io::{ErrorKind, Write},
  net::UdpSocket,
  process::{Command, Stdio},
  time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use bevy_agones_cluster::{
  SESSION_TOKEN_ANNOTATION,
  protocol::{ClientMessage, Connection, MAX_DATAGRAM, ServerMessage},
};
use serde_json::{Value, json};

fn main() -> Result<()> {
  let arguments: Vec<String> = env::args().skip(1).collect();
  match arguments.first().map(String::as_str) {
    Some("allocate") if arguments.len() <= 3 => {
      let namespace = arguments.get(1).map(String::as_str).unwrap_or("bevy-games");
      let fleet = arguments.get(2).map(String::as_str).unwrap_or("bevy-arena");
      allocate(namespace, fleet)
    }
    Some("play") if (2 ..= 4).contains(&arguments.len()) => {
      let connection: Connection = serde_json::from_slice(&fs::read(&arguments[1])?)?;
      play(connection, &arguments[2 ..])
    }
    Some("local") if arguments.len() <= 3 => play(
      Connection {
        game_server: "local".to_owned(),
        address: "127.0.0.1".to_owned(),
        port: 7777,
        token: "local".to_owned(),
      },
      &arguments[1 ..],
    ),
    _ => bail!(
      "usage:\n  clusterctl allocate [namespace] [fleet]\n  clusterctl play connection.json \
       [name] [seconds]\n  clusterctl local [name] [seconds]"
    ),
  }
}

fn allocate(namespace: &str, fleet: &str) -> Result<()> {
  let token = uuid::Uuid::new_v4().to_string();
  let request = json!({
    "apiVersion": "allocation.agones.dev/v1",
    "kind": "GameServerAllocation",
    "metadata": { "namespace": namespace },
    "spec": {
      "selectors": [{ "matchLabels": { "agones.dev/fleet": fleet }, "gameServerState": "Ready" }],
      "metadata": { "annotations": { (SESSION_TOKEN_ANNOTATION): &token } }
    }
  });
  let mut child = Command::new("kubectl")
    .args([
      "create",
      "--request-timeout=15s",
      "-n",
      namespace,
      "-f",
      "-",
      "-o",
      "json",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .context("start kubectl; install it and select the intended context first")?;
  let write_result = (|| -> Result<()> {
    let mut input = child.stdin.take().context("kubectl stdin unavailable")?;
    serde_json::to_writer(&mut input, &request)?;
    input.flush()?;
    Ok(())
  })();
  let response = child.wait_with_output()?;
  ensure!(
    response.status.success(),
    "allocation request failed: {}",
    String::from_utf8_lossy(&response.stderr)
  );
  write_result?;
  let response: Value = serde_json::from_slice(&response.stdout)?;
  let status = &response["status"];
  ensure!(
    status["state"] == "Allocated",
    "no Ready room available (state={}); wait for FleetAutoscaler capacity, then retry",
    status["state"]
  );
  let port = status["ports"]
    .as_array()
    .and_then(|ports| ports.iter().find(|port| port["name"] == "game"))
    .and_then(|port| port["port"].as_u64())
    .and_then(|port| u16::try_from(port).ok())
    .filter(|port| *port > 0)
    .context("allocation has no game UDP port")?;
  let connection = Connection {
    game_server: status["gameServerName"]
      .as_str()
      .context("missing GameServer name")?
      .to_owned(),
    address: status["address"]
      .as_str()
      .filter(|address| !address.is_empty())
      .context("missing address")?
      .to_owned(),
    port,
    token,
  };
  println!("{}", serde_json::to_string_pretty(&connection)?);
  Ok(())
}

fn play(connection: Connection, arguments: &[String]) -> Result<()> {
  let name = arguments.first().map(String::as_str).unwrap_or("player");
  ensure!(
    !name.trim().is_empty() && name.len() <= 24,
    "name must contain 1..=24 UTF-8 bytes"
  );
  let seconds: u64 = arguments
    .get(1)
    .map(String::as_str)
    .unwrap_or("15")
    .parse()?;
  ensure!((1 ..= 3600).contains(&seconds), "seconds must be 1..=3600");
  let bind = if connection.address.contains(':') {
    "[::]:0"
  } else {
    "0.0.0.0:0"
  };
  let socket = UdpSocket::bind(bind)?;
  socket.connect((connection.address.as_str(), connection.port))?;
  socket.set_read_timeout(Some(Duration::from_millis(100)))?;
  let join = serde_json::to_vec(&ClientMessage::Join {
    token: connection.token,
    name: name.to_owned(),
  })?;
  let started = Instant::now();
  let mut last_join = None::<Instant>;
  let mut player_id = None;
  let mut next_log = 0;
  let mut last_snapshot = None::<Instant>;
  let mut buffer = [0u8; MAX_DATAGRAM];
  while started.elapsed() < Duration::from_secs(seconds) {
    let elapsed = started.elapsed();
    if player_id.is_none() {
      ensure!(
        elapsed < Duration::from_secs(10),
        "room did not accept the join request within 10 seconds"
      );
      if last_join.is_none_or(|last| last.elapsed() >= Duration::from_millis(500)) {
        socket.send(&join)?;
        last_join = Some(Instant::now());
      }
    } else {
      let angle = elapsed.as_secs_f32();
      socket.send(&serde_json::to_vec(&ClientMessage::Input {
        direction: [angle.cos(), angle.sin()],
      })?)?;
    }
    match socket.recv(&mut buffer) {
      Ok(length) => match serde_json::from_slice::<ServerMessage>(&buffer[.. length])? {
        ServerMessage::Welcome { player_id: id } => {
          player_id = Some(id);
          println!("joined {} as player {id}", connection.game_server);
        }
        ServerMessage::Snapshot { tick, players } => {
          last_snapshot = Some(Instant::now());
          if elapsed.as_secs() >= next_log {
            println!(
              "tick={tick} players={} self={:?}",
              players.len(),
              players
                .iter()
                .find(|player| Some(player.id) == player_id)
                .map(|player| player.position)
            );
            next_log = elapsed.as_secs() + 1;
          }
        }
        ServerMessage::Error { message } => eprintln!("server: {message}"),
        ServerMessage::SessionEnded { reason } => {
          println!("session ended: {reason}");
          return Ok(());
        }
      },
      Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
      Err(error) => return Err(error.into()),
    }
    if player_id.is_some() {
      ensure!(
        last_snapshot.unwrap_or(started).elapsed() < Duration::from_secs(5),
        "no game snapshots for 5 seconds"
      );
    }
  }
  ensure!(
    player_id.is_some() && last_snapshot.is_some(),
    "no playable session established"
  );
  socket.send(&serde_json::to_vec(&ClientMessage::Leave)?)?;
  Ok(())
}
