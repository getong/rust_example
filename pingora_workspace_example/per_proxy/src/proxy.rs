use std::{net::SocketAddr, sync::Arc, time::Duration};

use async_trait::async_trait;
use pingora_core::{Result, upstreams::peer::HttpPeer};
use pingora_http::{RequestHeader, ResponseHeader};
use pingora_proxy::{ProxyHttp, Session};
use tokio::{
  sync::{OwnedSemaphorePermit, Semaphore},
  time::timeout,
};

use crate::timeouts::Timeouts;

pub struct MyProxy {
  pub stable_upstream: SocketAddr,
  pub beta_upstream: SocketAddr,
  pub upstream_tls: bool,
  pub upstream_host: String,
  pub timeouts: Timeouts,
  pub request_slots: Arc<Semaphore>,
  pub request_queue_timeout: Duration,
}

pub struct MyCtx {
  beta_user: bool,
  request_permit: Option<OwnedSemaphorePermit>,
}

fn check_beta_user(request: &RequestHeader) -> bool {
  request.headers.contains_key("beta-flag")
}

#[async_trait]
impl ProxyHttp for MyProxy {
  type CTX = MyCtx;

  fn new_ctx(&self) -> Self::CTX {
    MyCtx {
      beta_user: false,
      request_permit: None,
    }
  }

  async fn request_filter(&self, session: &mut Session, ctx: &mut Self::CTX) -> Result<bool> {
    session.set_read_timeout(Some(Duration::from_secs(
      self.timeouts.downstream_read_timeout_secs.get(),
    )));
    session.set_write_timeout(Some(Duration::from_secs(
      self.timeouts.downstream_write_timeout_secs.get(),
    )));
    let keepalive = match self.timeouts.downstream_keepalive_secs {
      0 => None,
      seconds => Some(seconds),
    };
    session.set_keepalive(keepalive);
    ctx.beta_user = check_beta_user(session.req_header());
    match timeout(
      self.request_queue_timeout,
      Arc::clone(&self.request_slots).acquire_owned(),
    )
    .await
    {
      Ok(Ok(permit)) => ctx.request_permit = Some(permit),
      _ => {
        session.set_keepalive(None);
        let mut response = ResponseHeader::build(503, Some(3))?;
        response.insert_header("Content-Length", "0")?;
        response.insert_header("Retry-After", "1")?;
        response.insert_header("Connection", "close")?;
        session
          .write_response_header(Box::new(response), true)
          .await?;
        return Ok(true);
      }
    }
    Ok(false)
  }

  async fn logging(
    &self,
    _session: &mut Session,
    _error: Option<&pingora_core::Error>,
    ctx: &mut Self::CTX,
  ) {
    drop(ctx.request_permit.take());
  }

  async fn upstream_peer(
    &self,
    _session: &mut Session,
    ctx: &mut Self::CTX,
  ) -> Result<Box<HttpPeer>> {
    let address = if ctx.beta_user {
      self.beta_upstream
    } else {
      self.stable_upstream
    };
    let mut peer = HttpPeer::new(address, self.upstream_tls, self.upstream_host.clone());
    peer.options.connection_timeout = Some(Duration::from_secs(
      self.timeouts.connect_timeout_secs.get(),
    ));
    peer.options.total_connection_timeout = Some(Duration::from_secs(
      self.timeouts.total_connect_timeout_secs.get(),
    ));
    peer.options.read_timeout = Some(Duration::from_secs(
      self.timeouts.upstream_read_timeout_secs.get(),
    ));
    peer.options.write_timeout = Some(Duration::from_secs(
      self.timeouts.upstream_write_timeout_secs.get(),
    ));
    peer.options.idle_timeout = Some(Duration::from_secs(
      self.timeouts.upstream_idle_timeout_secs.get(),
    ));
    Ok(Box::new(peer))
  }

  async fn upstream_request_filter(
    &self,
    _session: &mut Session,
    upstream_request: &mut RequestHeader,
    _ctx: &mut Self::CTX,
  ) -> Result<()> {
    upstream_request.insert_header("Host", &self.upstream_host)?;
    Ok(())
  }

  async fn response_filter(
    &self,
    _session: &mut Session,
    upstream_response: &mut ResponseHeader,
    ctx: &mut Self::CTX,
  ) -> Result<()> {
    let route = if ctx.beta_user { "beta" } else { "stable" };
    upstream_response.insert_header("x-proxy-route", route)?;
    Ok(())
  }
}
