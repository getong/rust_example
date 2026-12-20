mod store;

use std::{collections::HashSet, io::BufRead, path::PathBuf, time::Duration};

use anyhow::{Context, Result, bail};
use futures::StreamExt;
use libp2p::{
  PeerId, Swarm, SwarmBuilder,
  kad::{self, Event as KademliaEvent, Quorum, Record, RecordKey},
  mdns, noise,
  swarm::{NetworkBehaviour, SwarmEvent},
  tcp, yamux,
};
use store::RocksDbStore;
use tokio::sync::mpsc;

#[derive(NetworkBehaviour)]
#[behaviour(to_swarm = "MyBehaviourEvent")]
struct MyBehaviour {
  kademlia: kad::Behaviour<RocksDbStore>,
  mdns: mdns::tokio::Behaviour,
}

impl MyBehaviour {
  fn new(peer_id: PeerId, store: RocksDbStore) -> Result<Self> {
    let mut kademlia = kad::Behaviour::new(peer_id, store);
    kademlia.set_mode(Some(kad::Mode::Server));
    Ok(Self {
      kademlia,
      mdns: mdns::tokio::Behaviour::new(mdns::Config::default(), peer_id)?,
    })
  }

  fn known_peers(&mut self) -> HashSet<PeerId> {
    self
      .kademlia
      .kbuckets()
      .flat_map(|bucket| {
        bucket
          .iter()
          .map(|entry| *entry.node.key.preimage())
          .collect::<Vec<_>>()
      })
      .collect()
  }
}

#[derive(Debug)]
enum MyBehaviourEvent {
  Kademlia(Box<KademliaEvent>),
  Mdns(mdns::Event),
}

impl From<KademliaEvent> for MyBehaviourEvent {
  fn from(event: KademliaEvent) -> Self {
    Self::Kademlia(Box::new(event))
  }
}

impl From<mdns::Event> for MyBehaviourEvent {
  fn from(event: mdns::Event) -> Self {
    Self::Mdns(event)
  }
}

#[tokio::main]
async fn main() -> Result<()> {
  let path = data_directory()?;
  let shutdown = shutdown_signal()?;
  let (identity, store) = tokio::task::spawn_blocking(move || RocksDbStore::open(&path))
    .await
    .context("join RocksDB startup")??;
  let peer_id = identity.public().to_peer_id();
  let behaviour = MyBehaviour::new(peer_id, store)?;
  let swarm = SwarmBuilder::with_existing_identity(identity)
    .with_tokio()
    .with_tcp(
      tcp::Config::default(),
      noise::Config::new,
      yamux::Config::default,
    )?
    .with_behaviour(|_| behaviour)?
    .with_swarm_config(|config| config.with_idle_connection_timeout(Duration::from_secs(60)))
    .build();
  println!("节点ID: {peer_id}");
  println!("命令: GET key / PUT key value / GET_PROVIDERS key / PUT_PROVIDER key / QUIT");
  let mut swarm = swarm;
  let result = run(&mut swarm, shutdown).await;
  println!("正在关闭节点并同步 RocksDB...");
  let cleanup = tokio::task::spawn_blocking(move || {
    let flushed = swarm.behaviour_mut().kademlia.store_mut().flush();
    drop(swarm);
    flushed
  })
  .await
  .context("join RocksDB shutdown")?;
  result.and(cleanup)
}

fn data_directory() -> Result<PathBuf> {
  let mut arguments = std::env::args_os().skip(1);
  match (arguments.next(), arguments.next(), arguments.next()) {
    (None, None, None) => Ok(PathBuf::from("data/libp2p_kademlia")),
    (Some(flag), Some(path), None) if flag == "--data-dir" => Ok(PathBuf::from(path)),
    _ => bail!("usage: libp2p_kademlia_example [--data-dir PATH]"),
  }
}

async fn run(
  swarm: &mut Swarm<MyBehaviour>,
  shutdown: impl Future<Output = std::io::Result<()>>,
) -> Result<()> {
  swarm.listen_on("/ip4/127.0.0.1/tcp/0".parse()?)?;
  let mut stdin = input_lines()?;
  let mut connected_timer = tokio::time::interval(Duration::from_secs(3));
  let mut known_timer = tokio::time::interval(Duration::from_secs(5));
  tokio::pin!(shutdown);
  loop {
    tokio::select! {
      biased;
      signal = &mut shutdown => {
        signal.context("receive shutdown signal")?;
        break;
      }
      line = stdin.recv() => {
        match line {
          Some(Ok(line)) if line.trim() == "QUIT" => break,
          Some(Ok(line)) => handle_input_line(&mut swarm.behaviour_mut().kademlia, &line),
          Some(Err(error)) => return Err(error).context("read stdin"),
          None => break,
        }
      }
      event = swarm.select_next_some() => {
        match event {
          SwarmEvent::NewListenAddr { address, .. } => println!("本地监听地址: {address}"),
          SwarmEvent::Behaviour(MyBehaviourEvent::Mdns(mdns::Event::Discovered(peers))) => {
            for (peer, address) in peers {
              swarm.behaviour_mut().kademlia.add_address(&peer, address);
            }
          }
          SwarmEvent::Behaviour(MyBehaviourEvent::Mdns(mdns::Event::Expired(peers))) => {
            for (peer, address) in peers {
              swarm.behaviour_mut().kademlia.remove_address(&peer, &address);
            }
          }
          SwarmEvent::Behaviour(MyBehaviourEvent::Kademlia(event)) => println!("Kademlia: {event:?}"),
          _ => {}
        }
      }
      _ = connected_timer.tick() => {
        for peer in swarm.connected_peers() {
          println!("swarm connected peer is {peer}");
        }
      }
      _ = known_timer.tick() => {
        for peer in swarm.behaviour_mut().known_peers() {
          println!("swarm kad connected peer is {peer}");
        }
      }
    }
    swarm.behaviour_mut().kademlia.store_mut().check_health()?;
  }
  Ok(())
}

fn input_lines() -> std::io::Result<mpsc::Receiver<std::io::Result<String>>> {
  let (sender, receiver) = mpsc::channel(32);
  std::thread::Builder::new()
    .name("stdin".into())
    .spawn(move || {
      for line in std::io::stdin().lock().lines() {
        let failed = line.is_err();
        if sender.blocking_send(line).is_err() || failed {
          break;
        }
      }
    })?;
  Ok(receiver)
}

#[cfg(unix)]
fn shutdown_signal() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
  use tokio::signal::unix::{SignalKind, signal};
  let mut interrupt = signal(SignalKind::interrupt())?;
  let mut terminate = signal(SignalKind::terminate())?;
  Ok(async move {
    tokio::select! {
      _ = interrupt.recv() => Ok(()),
      _ = terminate.recv() => Ok(()),
    }
  })
}

#[cfg(not(unix))]
fn shutdown_signal() -> std::io::Result<impl Future<Output = std::io::Result<()>>> {
  Ok(tokio::signal::ctrl_c())
}

fn handle_input_line(kademlia: &mut kad::Behaviour<RocksDbStore>, line: &str) {
  let mut arguments = line.split_whitespace();
  let command = arguments.next();
  let Some(key) = arguments.next() else {
    eprintln!("需要命令和 key");
    return;
  };
  let key = RecordKey::new(&key);
  match command {
    Some("GET") => {
      kademlia.get_record(key);
    }
    Some("GET_PROVIDERS") => {
      kademlia.get_providers(key);
    }
    Some("PUT") => {
      let Some(value) = arguments.next() else {
        eprintln!("需要 value");
        return;
      };
      match kademlia.put_record(Record::new(key, value.as_bytes().to_vec()), Quorum::One) {
        Ok(_) => println!("本地记录已保存，正在发布"),
        Err(error) => eprintln!("无法写入记录: {error}"),
      }
    }
    Some("PUT_PROVIDER") => match kademlia.start_providing(key) {
      Ok(_) => println!("本地 provider 已保存，正在发布"),
      Err(error) => eprintln!("无法发布 provider: {error}"),
    },
    _ => eprintln!("支持 GET / GET_PROVIDERS / PUT / PUT_PROVIDER / QUIT"),
  }
}
