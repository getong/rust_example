use std::{env, path::PathBuf, thread, time::Duration};

use anyhow::{Context, Result};
use tracing::{debug, error, info, info_span, instrument, warn};
use tracing_appender::{non_blocking::WorkerGuard, rolling::Rotation};
use tracing_subscriber::{EnvFilter, fmt::writer::MakeWriterExt};

#[tokio::main]
async fn main() -> Result<()> {
  let _log_guard = init_tracing()?;
  let _demo_span = info_span!("vector_demo", service = env!("CARGO_PKG_NAME")).entered();

  info!(version = env!("CARGO_PKG_VERSION"), "application started");
  for request_id in 1 ..= 5 {
    handle_request(request_id);
  }
  info!(requests = 5, "application finished");
  Ok(())
}

fn init_tracing() -> Result<WorkerGuard> {
  let log_dir = env::var_os("LOG_DIR")
    .map(PathBuf::from)
    .unwrap_or_else(|| PathBuf::from("logs"));
  let file_appender = tracing_appender::rolling::RollingFileAppender::builder()
    .rotation(Rotation::DAILY)
    .filename_prefix("app")
    .filename_suffix("json")
    .build(&log_dir)
    .with_context(|| format!("failed to create log files in {}", log_dir.display()))?;
  let (file_writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
    .lossy(false)
    .finish(file_appender);
  let filter = env::var("RUST_LOG").unwrap_or_else(|_| "info,vector_tracing=debug".to_owned());

  tracing_subscriber::fmt()
    .with_env_filter(EnvFilter::try_new(filter).context("invalid RUST_LOG filter")?)
    .json()
    .flatten_event(true)
    .with_current_span(true)
    .with_span_list(true)
    .with_writer(file_writer.and(std::io::stdout))
    .try_init()
    .map_err(|error| anyhow::anyhow!("failed to install tracing subscriber: {error}"))?;

  Ok(guard)
}

#[instrument(name = "request", fields(http.method = "GET", http.path = "/demo"))]
fn handle_request(request_id: u64) {
  debug!("handling request");
  thread::sleep(Duration::from_millis(50));

  let status_code = match request_id {
    3 => {
      warn!(retry_count = 1, "upstream response was slow");
      200
    }
    4 => {
      error!(error_code = "DEMO_ERROR", "simulated upstream failure");
      500
    }
    _ => 200,
  };

  info!(status_code, "request completed");
}
