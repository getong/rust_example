use std::time::Duration;

use axum::{Json, Router, extract::State, http::Uri};
use clap::Parser;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Parser)]
#[command(about = "Run two asynchronous demo upstreams on Tokio")]
struct Args {
  #[arg(long, default_value_t = 8081)]
  stable_port: u16,

  #[arg(long, default_value_t = 8082)]
  beta_port: u16,

  #[arg(long, default_value_t = 0)]
  delay_ms: u64,
}

#[derive(Clone)]
struct Upstream {
  route: &'static str,
  delay: Duration,
}

async fn respond(State(upstream): State<Upstream>, uri: Uri) -> Json<Value> {
  if !upstream.delay.is_zero() {
    tokio::time::sleep(upstream.delay).await;
  }
  Json(json!({
    "upstream": upstream.route,
    "path": uri.path_and_query().map_or("/", |path| path.as_str()),
  }))
}

async fn shutdown() {
  if let Err(error) = tokio::signal::ctrl_c().await {
    eprintln!("Failed to listen for Ctrl+C: {error}");
  }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
  let args = Args::parse();
  let (stable_listener, beta_listener) = tokio::try_join!(
    TcpListener::bind(("127.0.0.1", args.stable_port)),
    TcpListener::bind(("127.0.0.1", args.beta_port)),
  )?;
  let delay = Duration::from_millis(args.delay_ms);
  let stable = Router::new().fallback(respond).with_state(Upstream {
    route: "stable",
    delay,
  });
  let beta = Router::new().fallback(respond).with_state(Upstream {
    route: "beta",
    delay,
  });

  println!("stable: http://{}", stable_listener.local_addr()?);
  println!("beta: http://{}", beta_listener.local_addr()?);

  tokio::try_join!(
    async {
      axum::serve(stable_listener, stable)
        .with_graceful_shutdown(shutdown())
        .await
    },
    async {
      axum::serve(beta_listener, beta)
        .with_graceful_shutdown(shutdown())
        .await
    },
  )?;
  Ok(())
}
