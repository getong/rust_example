use std::{
  io::ErrorKind,
  net::{SocketAddr, UdpSocket},
  time::Duration,
};

use bevy::{
  app::{AppExit, ScheduleRunnerPlugin},
  log::LogPlugin,
  prelude::*,
};
use tokio::sync::mpsc;

use crate::{
  config::Config,
  protocol::{ClientMessage, MAX_DATAGRAM, PlayerState, ServerMessage},
  room::Room,
};

const RECEIVE_BUDGET: usize = 256;

pub enum ClusterCommand {
  Health,
  Shutdown,
}

pub enum ClusterEvent {
  Allocated(String),
  Stop,
  ShutdownComplete,
  Fatal(String),
}

#[derive(Resource)]
pub struct Bridge {
  pub commands: Option<mpsc::Sender<ClusterCommand>>,
  pub updates: mpsc::Receiver<ClusterEvent>,
  shutdown_sent: bool,
  health_timer: Timer,
}

impl Bridge {
  pub fn new(
    commands: Option<mpsc::Sender<ClusterCommand>>,
    updates: mpsc::Receiver<ClusterEvent>,
  ) -> Self {
    Self {
      commands,
      updates,
      shutdown_sent: false,
      health_timer: Timer::from_seconds(2.0, TimerMode::Repeating),
    }
  }
}

#[derive(Resource)]
struct Settings(Config);

#[derive(Resource)]
struct Transport(UdpSocket);

#[derive(Resource, Default)]
struct Tick(u64);

#[derive(Resource, Default)]
struct PlayerIds(u64);

#[derive(Component)]
struct Player {
  id: u64,
  peer: SocketAddr,
  name: String,
  position: Vec2,
  direction: Vec2,
  last_seen: f64,
}

pub fn run(config: Config, socket: UdpSocket, bridge: Bridge) -> AppExit {
  let mut app = App::new();
  app
    .add_plugins((
      MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_secs_f64(
        1.0 / 60.0,
      ))),
      LogPlugin::default(),
    ))
    .insert_resource(Time::<Fixed>::from_hz(30.0))
    .insert_resource(Settings(config))
    .insert_resource(Transport(socket))
    .insert_resource(bridge)
    .init_resource::<Room>()
    .init_resource::<Tick>()
    .init_resource::<PlayerIds>()
    .add_systems(
      Update,
      (
        drain_cluster_events,
        receive_packets,
        expire_players,
        manage_room,
      )
        .chain(),
    )
    .add_systems(FixedUpdate, (simulate, broadcast).chain());
  app.run()
}

fn drain_cluster_events(
  mut bridge: ResMut<Bridge>,
  mut room: ResMut<Room>,
  time: Res<Time<Real>>,
  mut exit: MessageWriter<AppExit>,
) {
  while let Ok(event) = bridge.updates.try_recv() {
    match event {
      ClusterEvent::Allocated(token) => room.allocate(token, time.elapsed_secs_f64()),
      ClusterEvent::Stop => {
        room.draining_since.get_or_insert(time.elapsed_secs_f64());
      }
      ClusterEvent::ShutdownComplete => {
        exit.write(AppExit::Success);
      }
      ClusterEvent::Fatal(error) => {
        error!("cluster bridge failed: {error}");
        room.draining_since.get_or_insert(time.elapsed_secs_f64());
        exit.write(AppExit::error());
      }
    }
  }
}

fn receive_packets(
  mut commands: Commands,
  transport: Res<Transport>,
  config: Res<Settings>,
  mut room: ResMut<Room>,
  time: Res<Time<Real>>,
  mut ids: ResMut<PlayerIds>,
  mut players: Query<&mut Player>,
) {
  if room.draining_since.is_some() {
    return;
  }
  let mut pending = Vec::<Player>::new();
  let mut buffer = [0u8; MAX_DATAGRAM + 1];
  let now = time.elapsed_secs_f64();
  for _ in 0 .. RECEIVE_BUDGET {
    let (length, peer) = match transport.0.recv_from(&mut buffer) {
      Ok(packet) => packet,
      Err(error) if error.kind() == ErrorKind::WouldBlock => break,
      Err(error) => {
        warn!("UDP receive failed: {error}");
        break;
      }
    };
    if length > MAX_DATAGRAM {
      send_error(&transport.0, peer, "packet too large");
      continue;
    }
    let message = match serde_json::from_slice::<ClientMessage>(&buffer[.. length]) {
      Ok(message) => message,
      Err(_) => {
        send_error(&transport.0, peer, "invalid message");
        continue;
      }
    };
    match message {
      ClientMessage::Join { token, name } => {
        if room.token.as_deref() != Some(token.as_str()) {
          send_error(&transport.0, peer, "room unavailable or invalid token");
          continue;
        }
        if name.trim().is_empty() || name.len() > 24 {
          send_error(&transport.0, peer, "name must contain 1..=24 UTF-8 bytes");
          continue;
        }
        if let Some(mut player) = players.iter_mut().find(|player| player.peer == peer) {
          player.last_seen = now;
          send(
            &transport.0,
            peer,
            &ServerMessage::Welcome {
              player_id: player.id,
            },
          );
          continue;
        }
        if let Some(player) = pending.iter().find(|player| player.peer == peer) {
          send(
            &transport.0,
            peer,
            &ServerMessage::Welcome {
              player_id: player.id,
            },
          );
          continue;
        }
        if players.iter().count() + pending.len() >= config.0.max_players {
          send_error(&transport.0, peer, "room full");
          continue;
        }
        ids.0 += 1;
        pending.push(Player {
          id: ids.0,
          peer,
          name,
          position: Vec2::ZERO,
          direction: Vec2::ZERO,
          last_seen: now,
        });
        room.observe_players(1, now);
        send(
          &transport.0,
          peer,
          &ServerMessage::Welcome { player_id: ids.0 },
        );
      }
      ClientMessage::Input { direction } => {
        let direction = Vec2::from_array(direction);
        if !direction.is_finite() {
          continue;
        }
        if let Some(mut player) = players.iter_mut().find(|player| player.peer == peer) {
          player.direction = direction
            .clamp(Vec2::splat(-1.0), Vec2::ONE)
            .normalize_or_zero();
          player.last_seen = now;
        }
      }
      ClientMessage::Leave => {
        if let Some(mut player) = players.iter_mut().find(|player| player.peer == peer) {
          player.last_seen = f64::NEG_INFINITY;
        }
        pending.retain(|player| player.peer != peer);
      }
    }
  }
  for player in pending {
    commands.spawn(player);
  }
}

fn expire_players(
  mut commands: Commands,
  players: Query<(Entity, &Player)>,
  time: Res<Time<Real>>,
  settings: Res<Settings>,
) {
  for (entity, player) in &players {
    if time.elapsed_secs_f64() - player.last_seen >= settings.0.player_timeout_seconds {
      commands.entity(entity).despawn();
    }
  }
}

fn simulate(mut players: Query<&mut Player>, time: Res<Time<Fixed>>, mut tick: ResMut<Tick>) {
  tick.0 += 1;
  for mut player in &mut players {
    let movement = player.direction * 5.0 * time.delta_secs();
    player.position = (player.position + movement).clamp(Vec2::splat(-50.0), Vec2::splat(50.0));
  }
}

fn broadcast(players: Query<&Player>, transport: Res<Transport>, tick: Res<Tick>, room: Res<Room>) {
  if !tick.0.is_multiple_of(3) || room.draining_since.is_some() {
    return;
  }
  let message = ServerMessage::Snapshot {
    tick: tick.0,
    players: players
      .iter()
      .map(|player| PlayerState {
        id: player.id,
        name: player.name.clone(),
        position: player.position.to_array(),
      })
      .collect(),
  };
  for player in &players {
    send(&transport.0, player.peer, &message);
  }
}

fn manage_room(
  mut room: ResMut<Room>,
  players: Query<&Player>,
  time: Res<Time<Real>>,
  settings: Res<Settings>,
  transport: Res<Transport>,
  mut bridge: ResMut<Bridge>,
  mut exit: MessageWriter<AppExit>,
) {
  let now = time.elapsed_secs_f64();
  room.observe_players(players.iter().count(), now);
  if let Some(reason) = room.expiry_reason(now, &settings.0) {
    info!("ending session: {reason}");
    room.draining_since = Some(now);
  }
  if let Some(started) = room.draining_since {
    if !bridge.shutdown_sent {
      for player in &players {
        send(
          &transport.0,
          player.peer,
          &ServerMessage::SessionEnded {
            reason: "room shutting down".to_owned(),
          },
        );
      }
      if let Some(sender) = &bridge.commands {
        match sender.try_send(ClusterCommand::Shutdown) {
          Ok(()) => bridge.shutdown_sent = true,
          Err(mpsc::error::TrySendError::Full(_)) => {}
          Err(mpsc::error::TrySendError::Closed(_)) => {
            exit.write(AppExit::error());
          }
        }
      } else {
        bridge.shutdown_sent = true;
        exit.write(AppExit::Success);
      }
    }
    if now - started >= 8.0 {
      error!("Agones shutdown deadline exceeded");
      exit.write(AppExit::error());
    }
    return;
  }
  bridge.health_timer.tick(time.delta());
  if bridge.health_timer.just_finished()
    && let Some(sender) = &bridge.commands
    && let Err(mpsc::error::TrySendError::Closed(_)) = sender.try_send(ClusterCommand::Health)
  {
    error!("Agones command channel closed");
    exit.write(AppExit::error());
  }
}

fn send_error(socket: &UdpSocket, peer: SocketAddr, message: &str) {
  send(
    socket,
    peer,
    &ServerMessage::Error {
      message: message.to_owned(),
    },
  );
}

fn send(socket: &UdpSocket, peer: SocketAddr, message: &ServerMessage) {
  if let Ok(payload) = serde_json::to_vec(message)
    && payload.len() <= MAX_DATAGRAM
    && let Err(error) = socket.send_to(&payload, peer)
    && error.kind() != ErrorKind::WouldBlock
  {
    debug!("UDP send to {peer} failed: {error}");
  }
}
