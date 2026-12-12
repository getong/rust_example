use std::num::NonZeroU64;

#[derive(clap::Args)]
pub struct Timeouts {
  #[arg(
    long,
    default_value = "5",
    help = "Upstream TCP connect timeout in seconds"
  )]
  pub connect_timeout_secs: NonZeroU64,

  #[arg(
    long,
    default_value = "10",
    help = "Overall upstream connection establishment timeout, including TLS"
  )]
  pub total_connect_timeout_secs: NonZeroU64,

  #[arg(
    long,
    default_value = "10",
    help = "Upstream response read timeout in seconds"
  )]
  pub upstream_read_timeout_secs: NonZeroU64,

  #[arg(
    long,
    default_value = "10",
    help = "Upstream request write timeout in seconds"
  )]
  pub upstream_write_timeout_secs: NonZeroU64,

  #[arg(
    long,
    default_value = "60",
    help = "Idle lifetime of pooled upstream connections in seconds"
  )]
  pub upstream_idle_timeout_secs: NonZeroU64,

  #[arg(
    long,
    default_value = "10",
    help = "Downstream request body read timeout in seconds"
  )]
  pub downstream_read_timeout_secs: NonZeroU64,

  #[arg(
    long,
    default_value = "10",
    help = "Downstream response write timeout in seconds"
  )]
  pub downstream_write_timeout_secs: NonZeroU64,

  #[arg(
    long,
    default_value_t = 60,
    help = "Downstream HTTP/1 keepalive timeout in seconds; 0 disables reuse"
  )]
  pub downstream_keepalive_secs: u64,
}
