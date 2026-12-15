use serde::{Deserialize, Serialize};

pub const MAX_DATAGRAM: usize = 4096;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientMessage {
  Join { token: String, name: String },
  Input { direction: [f32; 2] },
  Leave,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
  Welcome {
    player_id: u64,
  },
  Snapshot {
    tick: u64,
    players: Vec<PlayerState>,
  },
  Error {
    message: String,
  },
  SessionEnded {
    reason: String,
  },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlayerState {
  pub id: u64,
  pub name: String,
  pub position: [f32; 2],
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Connection {
  pub game_server: String,
  pub address: String,
  pub port: u16,
  pub token: String,
}
