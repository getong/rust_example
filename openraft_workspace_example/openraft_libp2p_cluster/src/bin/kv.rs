use std::time::Duration;

use anyhow::Context;
use clap::{Parser, Subcommand};
use libp2p::{
  Multiaddr, StreamProtocol, Transport,
  core::upgrade::Version,
  gossipsub,
  kad::{self, store::MemoryStore},
  mdns,
  request_response::{self, ProtocolSupport},
  tcp, websocket, yamux,
};
use openraft_libp2p_cluster::{
  app, groups,
  network::{
    proto_codec::UnifiedCodec,
    swarm::{Behaviour, KvClient, run_swarm_client_with_shutdown},
    transport::parse_p2p_addr,
  },
  proto::raft_kv::{
    DeleteValueRequest, GetValueRequest, ListPrefixRequest, RaftKvRequest, SetValueRequest,
    UpdateValueRequest, raft_kv_request::Op as KvRequestOp, raft_kv_response::Op as KvResponseOp,
  },
  signal, telemetry,
};
use tokio::sync::mpsc;

#[derive(Parser, Debug, Clone)]
#[command(author, version, about = "KV operations via libp2p protobuf protocol")]
pub struct Opt {
  /// Target node multiaddr including /p2p/<peerid>
  #[arg(long)]
  pub addr: String,

  /// Optional libp2p identity (protobuf). If absent, uses an ephemeral key.
  #[arg(long)]
  pub key: Option<std::path::PathBuf>,

  /// RPC timeout seconds
  #[arg(long, default_value_t = 5)]
  pub timeout_secs: u64,

  /// Raft group id.
  #[arg(long, default_value = groups::USERS)]
  pub group: String,

  #[command(flatten)]
  pub websocket: app::WebsocketOpt,

  #[command(subcommand)]
  pub cmd: Command,
}

#[derive(Subcommand, Debug, Clone)]
pub enum Command {
  Get { key: String },
  Set { key: String, value: String },
  Update { key: String, value: String },
  Delete { key: String },
  ListPrefix { prefix: String },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
  telemetry::init_tracing(false);

  let opt = Opt::parse();

  let (peer, maddr) = parse_p2p_addr(&opt.addr).context("invalid --addr")?;

  let local_key = opt.websocket.tls.load_identity(opt.key.as_deref())?;

  let mut swarm = libp2p::SwarmBuilder::with_existing_identity(local_key)
    .with_tokio()
    .with_tcp(
      tcp::Config::default(),
      |key: &libp2p::identity::Keypair| {
        openraft_libp2p_cluster::tls_security::SecurityUpgrade::tcp(key, &opt.websocket.tls)
      },
      yamux::Config::default,
    )
    .context("build TCP security and yamux")?
    .with_other_transport(|key| {
      openraft_libp2p_cluster::tls_security::quic_transport(key, &opt.websocket.tls)
    })?
    .with_other_transport(
      |key| -> Result<_, Box<dyn std::error::Error + Send + Sync>> {
        let dns_transport =
          app::build_dns_transport(|| tcp::tokio::Transport::new(tcp::Config::default()));
        let mut ws_transport = websocket::Config::new(dns_transport);
        app::apply_websocket_limits(&mut ws_transport, &opt.websocket);
        app::apply_websocket_tls(&mut ws_transport, &opt.websocket)
          .map_err(|e| -> Box<dyn std::error::Error + Send + Sync> { e.into() })?;
        let security = openraft_libp2p_cluster::tls_security::SecurityUpgrade::websocket(
          key,
          &opt.websocket.tls,
        )?;
        Ok(
          ws_transport
            .upgrade(Version::V1Lazy)
            .authenticate(security)
            .multiplex(yamux::Config::default()),
        )
      },
    )
    .context("build websocket transport")?
    .with_dns()
    .context("build DNS transport")?
    .with_behaviour(|key| {
      let cfg = request_response::Config::default();
      let peer_id = libp2p::PeerId::from(key.public());
      let mdns = mdns::tokio::Behaviour::new(mdns::Config::default(), peer_id)?;
      let mut kad = kad::Behaviour::new(peer_id, MemoryStore::new(peer_id));
      kad.set_mode(Some(kad::Mode::Client));
      let gossipsub_config = openraft_libp2p_cluster::network::swarm::build_gossipsub_config()
        .map_err(|e| anyhow::anyhow!("gossipsub config error: {e}"))?;
      let gossipsub = gossipsub::Behaviour::new(
        gossipsub::MessageAuthenticity::Signed(key.clone()),
        gossipsub_config,
      )
      .map_err(|e| anyhow::anyhow!("gossipsub init error: {e}"))?;
      let ping = app::build_ping_behaviour();

      Ok(Behaviour {
        rpc: request_response::Behaviour::with_codec(
          UnifiedCodec::default(),
          [(
            StreamProtocol::new(openraft_libp2p_cluster::network::swarm::UNIFIED_RPC_PROTOCOL),
            ProtocolSupport::Full,
          )],
          cfg,
        ),
        gossipsub,
        ping,
        mdns,
        kad,
      })
    })
    .context("build behaviour")?
    .build();

  let listen: Multiaddr = "/ip4/127.0.0.1/tcp/0".parse().expect("static addr");
  let _ = swarm.listen_on(listen);

  let (cmd_tx, cmd_rx) = mpsc::channel(64);
  let client = KvClient::new(cmd_tx, Duration::from_secs(opt.timeout_secs));
  let shutdown = signal::spawn_handler();
  tokio::spawn(run_swarm_client_with_shutdown(
    swarm,
    cmd_rx,
    shutdown.shutdown_rx(),
  ));

  client.connect(peer, maddr.clone()).await?;

  let req = match opt.cmd {
    Command::Get { key } => RaftKvRequest {
      group_id: opt.group.clone(),
      local_physical: false,
      op: Some(KvRequestOp::Get(GetValueRequest { key })),
    },
    Command::Set { key, value } => RaftKvRequest {
      group_id: opt.group.clone(),
      local_physical: false,
      op: Some(KvRequestOp::Set(SetValueRequest { key, value })),
    },
    Command::Update { key, value } => RaftKvRequest {
      group_id: opt.group.clone(),
      local_physical: false,
      op: Some(KvRequestOp::Update(UpdateValueRequest { key, value })),
    },
    Command::Delete { key } => RaftKvRequest {
      group_id: opt.group.clone(),
      local_physical: false,
      op: Some(KvRequestOp::Delete(DeleteValueRequest { key })),
    },
    Command::ListPrefix { prefix } => RaftKvRequest {
      group_id: opt.group.clone(),
      local_physical: false,
      op: Some(KvRequestOp::ListPrefix(ListPrefixRequest { prefix })),
    },
  };

  let resp = client.request(peer, req).await.context("kv request")?;

  match resp.op {
    Some(KvResponseOp::Get(resp)) => {
      println!("found: {}, value: {}", resp.found, resp.value);
    }
    Some(KvResponseOp::Set(resp)) => {
      println!("ok: {}, value: {}", resp.ok, resp.value);
    }
    Some(KvResponseOp::Update(resp)) => {
      println!("ok: {}, value: {}", resp.ok, resp.value);
    }
    Some(KvResponseOp::Delete(resp)) => {
      println!("ok: {}", resp.ok);
    }
    Some(KvResponseOp::ListPrefix(resp)) => {
      for entry in resp.entries {
        println!("{}={}", entry.key, entry.value);
      }
    }
    Some(KvResponseOp::ShardAdmin(resp)) => {
      println!("{}", resp.payload);
    }
    Some(KvResponseOp::Error(resp)) => {
      println!("error: {}", resp.message);
    }
    None => {
      println!("error: empty response");
    }
  }

  Ok(())
}
