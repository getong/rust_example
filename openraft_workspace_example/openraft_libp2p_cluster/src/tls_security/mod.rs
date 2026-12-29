use std::{io, path::PathBuf};

use futures::{
  AsyncRead, AsyncWrite, FutureExt,
  future::{BoxFuture, Either},
};
use libp2p::{
  PeerId,
  core::upgrade::{InboundConnectionUpgrade, OutboundConnectionUpgrade, UpgradeInfo},
  identity, noise,
};

mod config;
mod identity_bundle;

pub use identity_bundle::{IdentityManifest, generate_identity};

#[derive(clap::Args, Clone, Debug, Default)]
pub struct TlsOpt {
  #[arg(
    long,
    help = "Load node.key, node.pub and TLS certificate/key from this generated bundle; enables \
            TLS-only and disables QUIC"
  )]
  pub tls_identity: Option<PathBuf>,

  #[arg(
    long,
    help = "Require libp2p TLS on TCP/WebSocket; disables Noise and QUIC"
  )]
  pub tls_only: bool,

  #[arg(
    long,
    help = "Require X25519MLKEM768 on TCP/WebSocket; disables Noise and QUIC"
  )]
  pub tls_require_post_quantum: bool,
}

pub fn quic_transport(
  key: &identity::Keypair,
  opt: &TlsOpt,
) -> libp2p::core::transport::Boxed<(PeerId, libp2p::core::muxing::StreamMuxerBox)> {
  use libp2p::{
    Transport,
    core::{muxing::StreamMuxerBox, transport::dummy::DummyTransport},
  };
  if opt.required() {
    DummyTransport::new().boxed()
  } else {
    libp2p::quic::tokio::Transport::new(libp2p::quic::Config::new(key))
      .map(|(peer, muxer), _| (peer, StreamMuxerBox::new(muxer)))
      .boxed()
  }
}

impl TlsOpt {
  pub fn identity_key_path(&self) -> Option<PathBuf> {
    self.tls_identity.as_ref().map(|path| path.join("node.key"))
  }

  pub fn load_identity(&self, path: Option<&std::path::Path>) -> anyhow::Result<identity::Keypair> {
    if let Some(bundle) = &self.tls_identity {
      let identity = identity_bundle::load_identity(bundle, path)?;
      config::TlsConfig::new(&identity, self)?;
      return Ok(identity);
    }
    match path {
      Some(path) => crate::app::load_or_create_keypair(path),
      None => Ok(identity::Keypair::generate_ed25519()),
    }
  }

  fn required(&self) -> bool {
    self.tls_only || self.tls_require_post_quantum || self.tls_identity.is_some()
  }
}

#[derive(Clone)]
pub struct SecurityUpgrade {
  tls: Option<config::TlsConfig>,
  noise: Option<noise::Config>,
}

impl SecurityUpgrade {
  pub fn tcp(key: &identity::Keypair, opt: &TlsOpt) -> anyhow::Result<Self> {
    Self::new(key, opt, true)
  }

  pub fn websocket(key: &identity::Keypair, opt: &TlsOpt) -> anyhow::Result<Self> {
    Self::new(key, opt, opt.required())
  }

  fn new(key: &identity::Keypair, opt: &TlsOpt, enable_tls: bool) -> anyhow::Result<Self> {
    Ok(Self {
      tls: enable_tls
        .then(|| config::TlsConfig::new(key, opt))
        .transpose()?,
      noise: (!opt.required())
        .then(|| noise::Config::new(key))
        .transpose()?,
    })
  }
}

impl UpgradeInfo for SecurityUpgrade {
  type Info = &'static str;
  type InfoIter = Vec<Self::Info>;

  fn protocol_info(&self) -> Self::InfoIter {
    self
      .tls
      .as_ref()
      .map(|_| "/tls/1.0.0")
      .into_iter()
      .chain(self.noise.as_ref().map(|_| "/noise"))
      .collect()
  }
}

type SecureStream<Socket> = Either<futures_rustls::TlsStream<Socket>, noise::Output<Socket>>;
type UpgradeFuture<Socket> = BoxFuture<'static, io::Result<(PeerId, SecureStream<Socket>)>>;

impl<Socket> InboundConnectionUpgrade<Socket> for SecurityUpgrade
where
  Socket: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
  type Output = (PeerId, SecureStream<Socket>);
  type Error = io::Error;
  type Future = UpgradeFuture<Socket>;

  fn upgrade_inbound(self, socket: Socket, protocol: Self::Info) -> Self::Future {
    async move {
      match (protocol, self.tls, self.noise) {
        ("/tls/1.0.0", Some(tls), _) => {
          let (peer, stream) = tls.accept(socket).await?;
          Ok((peer, Either::Left(stream)))
        }
        ("/noise", _, Some(noise)) => {
          let (peer, stream) = noise
            .upgrade_inbound(socket, "/noise")
            .await
            .map_err(io::Error::other)?;
          Ok((peer, Either::Right(stream)))
        }
        _ => Err(io::Error::other("security protocol is disabled")),
      }
    }
    .boxed()
  }
}

impl<Socket> OutboundConnectionUpgrade<Socket> for SecurityUpgrade
where
  Socket: AsyncRead + AsyncWrite + Send + Unpin + 'static,
{
  type Output = (PeerId, SecureStream<Socket>);
  type Error = io::Error;
  type Future = UpgradeFuture<Socket>;

  fn upgrade_outbound(self, socket: Socket, protocol: Self::Info) -> Self::Future {
    async move {
      match (protocol, self.tls, self.noise) {
        ("/tls/1.0.0", Some(tls), _) => {
          let (peer, stream) = tls.connect(socket).await?;
          Ok((peer, Either::Left(stream)))
        }
        ("/noise", _, Some(noise)) => {
          let (peer, stream) = noise
            .upgrade_outbound(socket, "/noise")
            .await
            .map_err(io::Error::other)?;
          Ok((peer, Either::Right(stream)))
        }
        _ => Err(io::Error::other("security protocol is disabled")),
      }
    }
    .boxed()
  }
}

#[cfg(test)]
mod tests;
