mod proxy;
mod timeouts;

use std::{
  net::SocketAddr,
  num::{NonZeroU64, NonZeroUsize},
  sync::Arc,
  time::Duration,
};

use clap::Parser;
use pingora_core::server::{Server, configuration::ServerConf};
use proxy::MyProxy;
use timeouts::Timeouts;
use tokio::sync::Semaphore;

#[derive(Parser)]
#[command(about = "Route requests using Pingora's per-request CTX")]
struct Args {
  #[arg(long, help = "Path to a native Pingora YAML configuration file")]
  conf: Option<String>,

  #[arg(long, help = "Worker threads per service; overrides the YAML setting")]
  threads: Option<NonZeroUsize>,

  #[arg(
    long,
    help = "Concurrent accept tasks per listener; overrides the YAML setting"
  )]
  listener_tasks_per_fd: Option<NonZeroUsize>,

  #[arg(
    long,
    default_value = "1024",
    help = "Maximum number of requests concurrently forwarded to upstreams"
  )]
  max_inflight_requests: NonZeroUsize,

  #[arg(
    long,
    default_value = "1000",
    help = "Maximum asynchronous wait for a request slot in milliseconds"
  )]
  request_queue_timeout_ms: NonZeroU64,

  #[arg(
    long,
    help = "Idle upstream pool capacity per worker; overrides the YAML setting"
  )]
  upstream_keepalive_pool_size: Option<NonZeroUsize>,

  #[arg(long, default_value = "127.0.0.1:6190")]
  listen: SocketAddr,

  #[arg(long, default_value = "127.0.0.1:8081")]
  stable_upstream: SocketAddr,

  #[arg(long, default_value = "127.0.0.1:8082")]
  beta_upstream: SocketAddr,

  #[arg(long)]
  upstream_tls: bool,

  #[arg(long, default_value = "localhost")]
  upstream_host: String,

  #[command(flatten)]
  timeouts: Timeouts,
}

fn main() -> pingora_core::Result<()> {
  let args = Args::parse();
  let mut configuration = match args.conf.as_ref() {
    Some(filename) => ServerConf::load_from_yaml(filename)?,
    None => ServerConf {
      version: 1,
      threads: std::thread::available_parallelism().map_or(2, NonZeroUsize::get),
      listener_tasks_per_fd: 2,
      ..ServerConf::default()
    },
  };
  if let Some(threads) = args.threads {
    configuration.threads = threads.get();
  }
  if let Some(listener_tasks) = args.listener_tasks_per_fd {
    configuration.listener_tasks_per_fd = listener_tasks.get();
  }
  if let Some(pool_size) = args.upstream_keepalive_pool_size {
    configuration.upstream_keepalive_pool_size = pool_size.get();
  }
  if configuration.threads == 0
    || configuration.listener_tasks_per_fd == 0
    || configuration.upstream_keepalive_pool_size == 0
  {
    return pingora_core::Error::e_explain(
      pingora_core::ErrorType::Custom("invalid configuration"),
      "threads, listener_tasks_per_fd and upstream_keepalive_pool_size must be greater than zero",
    );
  }
  if args.max_inflight_requests.get() > Semaphore::MAX_PERMITS {
    return pingora_core::Error::e_explain(
      pingora_core::ErrorType::Custom("invalid configuration"),
      "max-inflight-requests exceeds the Tokio semaphore capacity",
    );
  }
  rustls::crypto::aws_lc_rs::default_provider()
    .install_default()
    .map_err(|_| {
      pingora_core::Error::explain(
        pingora_core::ErrorType::InternalError,
        "failed to install the AWS-LC rustls crypto provider",
      )
    })?;
  let mut server = Server::new_with_opt_and_conf(None, configuration);
  server.bootstrap();

  let proxy = MyProxy {
    stable_upstream: args.stable_upstream,
    beta_upstream: args.beta_upstream,
    upstream_tls: args.upstream_tls,
    upstream_host: args.upstream_host,
    timeouts: args.timeouts,
    request_slots: Arc::new(Semaphore::new(args.max_inflight_requests.get())),
    request_queue_timeout: Duration::from_millis(args.request_queue_timeout_ms.get()),
  };
  let mut service = pingora_proxy::http_proxy_service(&server.configuration, proxy);
  service.add_tcp(&args.listen.to_string());

  eprintln!("Proxy listening on http://{}", args.listen);
  eprintln!(
    "stable -> {}, beta -> {}",
    args.stable_upstream, args.beta_upstream
  );
  eprintln!(
    "workers: {}, upstream idle pool capacity: {} per worker",
    server.configuration.threads, server.configuration.upstream_keepalive_pool_size
  );
  eprintln!(
    "accept tasks: {}, work stealing: {}, max inflight requests: {}",
    server.configuration.listener_tasks_per_fd,
    server.configuration.work_stealing,
    args.max_inflight_requests
  );

  server.add_service(service);
  server.run_forever();
}
