use std::{
  io::{BufRead, BufReader, ErrorKind},
  net::UdpSocket,
  process::{Child, ChildStdout, Command, Stdio},
  thread,
  time::{Duration, Instant},
};

use bevy_agones_cluster::protocol::{ClientMessage, MAX_DATAGRAM, ServerMessage};

struct RunningServer {
  child: Child,
  address: String,
  _output: Option<BufReader<ChildStdout>>,
}

impl RunningServer {
  fn start(join_seconds: &str, player_timeout: &str) -> Self {
    let child = Command::new(env!("CARGO_BIN_EXE_cluster-server"))
      .arg("--local")
      .env("GAME_BIND", "127.0.0.1:0")
      .env("MAX_PLAYERS", "1")
      .env("SESSION_MAX_SECONDS", "10")
      .env("SESSION_JOIN_SECONDS", join_seconds)
      .env("SESSION_EMPTY_SECONDS", "0.15")
      .env("PLAYER_TIMEOUT_SECONDS", player_timeout)
      .stdout(Stdio::piped())
      .stderr(Stdio::inherit())
      .spawn()
      .unwrap();
    let mut server = Self {
      child,
      address: String::new(),
      _output: None,
    };
    let mut output = BufReader::new(server.child.stdout.take().unwrap());
    let mut line = String::new();
    output.read_line(&mut line).unwrap();
    server.address = line
      .split_whitespace()
      .next()
      .unwrap()
      .strip_prefix("listening=")
      .unwrap()
      .to_owned();
    server._output = Some(output);
    server
  }

  fn socket(&self) -> UdpSocket {
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.connect(&self.address).unwrap();
    socket
      .set_read_timeout(Some(Duration::from_millis(100)))
      .unwrap();
    socket
  }

  fn expect_exit(&mut self) {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
      if let Some(status) = self.child.try_wait().unwrap() {
        assert!(status.success(), "server failed: {status}");
        return;
      }
      assert!(Instant::now() < deadline, "server did not recycle the room");
      thread::sleep(Duration::from_millis(20));
    }
  }
}

impl Drop for RunningServer {
  fn drop(&mut self) {
    let _ = self.child.kill();
    let _ = self.child.wait();
  }
}

fn send(socket: &UdpSocket, message: &ClientMessage) {
  socket.send(&serde_json::to_vec(message).unwrap()).unwrap();
}

fn receive(socket: &UdpSocket, predicate: impl Fn(&ServerMessage) -> bool) -> ServerMessage {
  let deadline = Instant::now() + Duration::from_secs(3);
  let mut buffer = [0u8; MAX_DATAGRAM];
  while Instant::now() < deadline {
    match socket.recv(&mut buffer) {
      Ok(length) => {
        let message = serde_json::from_slice(&buffer[.. length]).unwrap();
        if predicate(&message) {
          return message;
        }
      }
      Err(error) if matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {}
      Err(error) => panic!("receive failed: {error}"),
    }
  }
  panic!("expected message did not arrive");
}

fn join(socket: &UdpSocket, token: &str) {
  send(
    socket,
    &ClientMessage::Join {
      token: token.to_owned(),
      name: "alice".to_owned(),
    },
  );
}

#[test]
fn validates_membership_simulates_movement_and_recycles_empty_room() {
  let mut server = RunningServer::start("5", "3");
  let player = server.socket();
  join(&player, "wrong");
  receive(&player, |message| {
    matches!(message, ServerMessage::Error { .. })
  });
  join(&player, "local");
  let first = receive(&player, |message| {
    matches!(message, ServerMessage::Welcome { .. })
  });
  join(&player, "local");
  let repeated = receive(&player, |message| {
    matches!(message, ServerMessage::Welcome { .. })
  });
  assert_eq!(
    serde_json::to_value(first).unwrap(),
    serde_json::to_value(repeated).unwrap()
  );
  let other = server.socket();
  join(&other, "local");
  receive(
    &other,
    |message| matches!(message, ServerMessage::Error { message } if message == "room full"),
  );
  send(
    &player,
    &ClientMessage::Input {
      direction: [1000.0, 0.0],
    },
  );
  let moved = receive(
    &player,
    |message| matches!(message, ServerMessage::Snapshot { players, .. } if players.iter().any(|state| state.position[0] > 0.0)),
  );
  if let ServerMessage::Snapshot { players, .. } = moved {
    assert_eq!(players.len(), 1);
    assert!(players[0].position[0] <= 2.0);
    assert_eq!(players[0].position[1], 0.0);
  }
  send(&player, &ClientMessage::Leave);
  server.expect_exit();
}

#[test]
fn timed_out_player_does_not_keep_room_allocated_forever() {
  let mut server = RunningServer::start("5", "0.25");
  let player = server.socket();
  join(&player, "local");
  receive(&player, |message| {
    matches!(message, ServerMessage::Welcome { .. })
  });
  server.expect_exit();
}

#[test]
fn unclaimed_allocated_room_is_recycled() {
  let mut server = RunningServer::start("0.25", "3");
  server.expect_exit();
}
