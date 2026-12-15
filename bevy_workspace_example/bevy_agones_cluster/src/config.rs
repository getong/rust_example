use std::{env, net::SocketAddr, str::FromStr};

use anyhow::{Context, Result, ensure};

#[derive(Clone, Debug)]
pub struct Config {
  pub bind: SocketAddr,
  pub local: bool,
  pub max_players: usize,
  pub session_seconds: f64,
  pub join_seconds: f64,
  pub empty_seconds: f64,
  pub player_timeout_seconds: f64,
}

impl Config {
  pub fn from_env(local: bool) -> Result<Self> {
    let config = Self {
      bind: setting("GAME_BIND", "0.0.0.0:7777")?,
      local,
      max_players: setting("MAX_PLAYERS", "8")?,
      session_seconds: setting("SESSION_MAX_SECONDS", "300")?,
      join_seconds: setting("SESSION_JOIN_SECONDS", "60")?,
      empty_seconds: setting("SESSION_EMPTY_SECONDS", "15")?,
      player_timeout_seconds: setting("PLAYER_TIMEOUT_SECONDS", "10")?,
    };
    ensure!(
      (1 ..= 16).contains(&config.max_players),
      "MAX_PLAYERS must be 1..=16"
    );
    for (name, value) in [
      ("SESSION_MAX_SECONDS", config.session_seconds),
      ("SESSION_JOIN_SECONDS", config.join_seconds),
      ("SESSION_EMPTY_SECONDS", config.empty_seconds),
      ("PLAYER_TIMEOUT_SECONDS", config.player_timeout_seconds),
    ] {
      ensure!(
        value.is_finite() && value > 0.0,
        "{name} must be finite and positive"
      );
    }
    Ok(config)
  }
}

fn setting<Value: FromStr>(name: &str, fallback: &str) -> Result<Value>
where
  Value::Err: std::error::Error + Send + Sync + 'static,
{
  let text = match env::var(name) {
    Ok(text) => text,
    Err(env::VarError::NotPresent) => fallback.to_owned(),
    Err(error) => return Err(error.into()),
  };
  text.parse().with_context(|| format!("invalid {name}"))
}
