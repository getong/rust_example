use bevy::prelude::*;

use crate::config::Config;

#[derive(Resource, Debug, Default)]
pub struct Room {
  pub token: Option<String>,
  pub draining_since: Option<f64>,
  started_at: f64,
  ever_joined: bool,
  empty_since: Option<f64>,
}

impl Room {
  pub fn allocate(&mut self, token: String, now: f64) {
    if self.token.is_none() && self.draining_since.is_none() {
      self.token = Some(token);
      self.started_at = now;
    }
  }

  pub fn observe_players(&mut self, count: usize, now: f64) {
    if count > 0 {
      self.ever_joined = true;
      self.empty_since = None;
    } else if self.ever_joined && self.empty_since.is_none() {
      self.empty_since = Some(now);
    }
  }

  pub fn expiry_reason(&self, now: f64, config: &Config) -> Option<&'static str> {
    if self.token.is_none() || self.draining_since.is_some() {
      return None;
    }
    if now - self.started_at >= config.session_seconds {
      return Some("match time limit reached");
    }
    if !self.ever_joined && now - self.started_at >= config.join_seconds {
      return Some("no players joined the allocated room");
    }
    if self
      .empty_since
      .is_some_and(|empty| now - empty >= config.empty_seconds)
    {
      return Some("room empty");
    }
    None
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn config() -> Config {
    Config {
      bind: "127.0.0.1:7777".parse().unwrap(),
      local: true,
      max_players: 8,
      session_seconds: 300.0,
      join_seconds: 60.0,
      empty_seconds: 15.0,
      player_timeout_seconds: 10.0,
    }
  }

  #[test]
  fn ready_capacity_never_expires_before_allocation() {
    assert_eq!(Room::default().expiry_reason(10000.0, &config()), None);
  }

  #[test]
  fn repeated_allocation_updates_do_not_extend_join_deadline() {
    let mut room = Room::default();
    room.allocate("first".to_owned(), 10.0);
    room.allocate("first".to_owned(), 65.0);
    assert_eq!(room.expiry_reason(69.0, &config()), None);
    assert_eq!(
      room.expiry_reason(70.0, &config()),
      Some("no players joined the allocated room")
    );
  }

  #[test]
  fn reconnect_resets_empty_deadline_but_not_match_deadline() {
    let mut room = Room::default();
    room.allocate("token".to_owned(), 0.0);
    room.observe_players(1, 1.0);
    room.observe_players(0, 10.0);
    room.observe_players(1, 24.0);
    assert_eq!(room.expiry_reason(26.0, &config()), None);
    room.observe_players(0, 30.0);
    assert_eq!(room.expiry_reason(45.0, &config()), Some("room empty"));
    room.observe_players(1, 46.0);
    assert_eq!(
      room.expiry_reason(300.0, &config()),
      Some("match time limit reached")
    );
  }
}
