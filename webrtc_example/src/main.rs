use std::{
  sync::Arc,
  time::{Duration, Instant},
};

use bytes::Bytes;
use webrtc::{
  data_channel::{DataChannel, DataChannelEvent},
  media_stream::{
    MediaStreamTrack, Sample,
    track_local::{TrackLocal, static_sample::TrackLocalStaticSample},
    track_remote::{TrackRemote, TrackRemoteEvent},
  },
  peer_connection::{
    MIME_TYPE_VP8, MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler,
    RTCConfigurationBuilder, RTCIceCandidateInit, RTCIceConnectionState, RTCIceGatheringState,
    RTCPeerConnectionIceEvent, RTCPeerConnectionState, RTCSessionDescription, Registry,
    SettingEngineBuilder, StatsSelector, register_default_interceptors,
  },
  rtp_transceiver::{
    PayloadType, RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters,
    RTCRtpEncodingParameters, RtpCodecKind, RtpSender,
  },
  runtime::{Runtime, Sender, channel},
};

struct Signals {
  candidates: webrtc::runtime::Receiver<RTCIceCandidateInit>,
  connected: webrtc::runtime::Receiver<()>,
  data_channels: webrtc::runtime::Receiver<Arc<dyn DataChannel>>,
  tracks: webrtc::runtime::Receiver<Arc<dyn TrackRemote>>,
}

#[derive(Clone)]
struct Handler {
  name: &'static str,
  candidates: Sender<RTCIceCandidateInit>,
  connected: Sender<()>,
  data_channels: Sender<Arc<dyn DataChannel>>,
  tracks: Sender<Arc<dyn TrackRemote>>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
  async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
    println!("[{}] ICE gathering: {state}", self.name);
  }

  async fn on_ice_connection_state_change(&self, state: RTCIceConnectionState) {
    println!("[{}] ICE connection: {state}", self.name);
  }

  async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
    println!("[{}] PeerConnection: {state}", self.name);
    if state == RTCPeerConnectionState::Connected {
      let _ = self.connected.try_send(());
    }
  }

  async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
    if let Ok(init) = event.candidate.to_json()
      && !init.candidate.is_empty()
    {
      let _ = self.candidates.try_send(init);
    }
  }

  async fn on_data_channel(&self, dc: Arc<dyn DataChannel>) {
    let _ = self.data_channels.try_send(dc);
  }

  async fn on_track(&self, track: Arc<dyn TrackRemote>) {
    let _ = self.tracks.try_send(track);
  }
}

fn make_signals(name: &'static str) -> (Handler, Signals) {
  let (candidate_tx, candidates) = channel(128);
  let (connected_tx, connected) = channel(1);
  let (data_channel_tx, data_channels) = channel(8);
  let (track_tx, tracks) = channel(8);
  (
    Handler {
      name,
      candidates: candidate_tx,
      connected: connected_tx,
      data_channels: data_channel_tx,
      tracks: track_tx,
    },
    Signals {
      candidates,
      connected,
      data_channels,
      tracks,
    },
  )
}

async fn build_peer(
  handler: Handler,
  runtime: Arc<dyn Runtime>,
) -> webrtc::error::Result<Arc<dyn PeerConnection>> {
  let mut media = MediaEngine::default();
  media.register_codec(
    RTCRtpCodecParameters::default()
      .with_rtp_codec(
        RTCRtpCodec::default()
          .with_mime_type(MIME_TYPE_VP8.to_owned())
          .with_clock_rate(90000)
          .with_channels(0),
      )
      .with_payload_type(96),
    RtpCodecKind::Video,
  )?;
  let registry = register_default_interceptors(Registry::new(), &mut media)?;

  let config = RTCConfigurationBuilder::new().build();
  let pc = PeerConnectionBuilder::new()
    .with_configuration(config)
    .with_setting_engine(SettingEngineBuilder::new().build())
    .with_media_engine(media)
    .with_interceptor_registry(registry)
    .with_handler(Arc::new(handler))
    .with_runtime(runtime)
    .with_udp_addrs(vec!["127.0.0.1:0"])
    .build()
    .await?;

  Ok(Arc::new(pc))
}

fn make_video_track(ssrc: u32) -> webrtc::error::Result<Arc<TrackLocalStaticSample>> {
  Ok(Arc::new(TrackLocalStaticSample::new(
    Instant::now(),
    MediaStreamTrack::new(
      "demo-stream".to_owned(),
      "demo-video".to_owned(),
      "demo-video-label".to_owned(),
      RtpCodecKind::Video,
      vec![
        RTCRtpEncodingParameters::default()
          .with_rtp_coding_parameters(RTCRtpCodingParameters::default().with_ssrc(ssrc))
          .with_codec(
            RTCRtpCodec::default()
              .with_mime_type(MIME_TYPE_VP8.to_owned())
              .with_clock_rate(90000)
              .with_channels(0),
          ),
      ],
    ),
  )?))
}

async fn relay_candidates(
  offerer: Arc<dyn PeerConnection>,
  answerer: Arc<dyn PeerConnection>,
  mut from_offerer: webrtc::runtime::Receiver<RTCIceCandidateInit>,
  mut from_answerer: webrtc::runtime::Receiver<RTCIceCandidateInit>,
) {
  loop {
    tokio::select! {
        Some(candidate) = from_offerer.recv() => {
            println!("[signal] ICE candidate offerer -> answerer");
            if let Err(err) = answerer.add_ice_candidate(candidate).await {
                eprintln!("[signal] add_ice_candidate on answerer: {err}");
            }
        }
        Some(candidate) = from_answerer.recv() => {
            println!("[signal] ICE candidate answerer -> offerer");
            if let Err(err) = offerer.add_ice_candidate(candidate).await {
                eprintln!("[signal] add_ice_candidate on offerer: {err}");
            }
        }
        else => break,
    }
  }
}

async fn run_offerer_datachannel(dc: Arc<dyn DataChannel>) -> webrtc::error::Result<()> {
  let mut sent = 0u32;
  while let Some(event) = dc.poll().await {
    match event {
      DataChannelEvent::OnOpen => {
        println!("[data] offerer: channel open (DCEP/SCTP ready)");
        dc.send_text("ping-1").await?;
        sent = 1;
      }
      DataChannelEvent::OnMessage(msg) => {
        println!(
          "[data] offerer received: {}",
          String::from_utf8_lossy(&msg.data)
        );
        if sent < 3 {
          sent += 1;
          dc.send_text(&format!("ping-{sent}")).await?;
        } else {
          break;
        }
      }
      DataChannelEvent::OnClose => break,
      _ => {}
    }
  }
  Ok(())
}

async fn run_answerer_datachannel(dc: Arc<dyn DataChannel>) -> webrtc::error::Result<()> {
  println!("[data] answerer: incoming channel '{}'", dc.label().await?);
  let mut received = 0u32;
  while let Some(event) = dc.poll().await {
    if let DataChannelEvent::OnMessage(msg) = event {
      println!(
        "[data] answerer received: {}",
        String::from_utf8_lossy(&msg.data)
      );
      received += 1;
      dc.send_text(&format!("pong-{received}")).await?;
      if received >= 3 {
        break;
      }
    }
  }
  Ok(())
}

async fn send_video(
  track: Arc<TrackLocalStaticSample>,
  ssrc: u32,
  pt: PayloadType,
) -> webrtc::error::Result<()> {
  for frame in 1 ..= 6u8 {
    let payload = Bytes::from(vec![frame; 64]);
    match track
      .sample_writer(ssrc, pt)
      .write_sample(
        &Sample::new(Instant::now())
          .with_data(payload)
          .with_duration(Duration::from_millis(33)),
      )
      .await
    {
      Ok(()) => println!("[media] offerer sent VP8 sample #{frame} (RTP/SRTP)"),
      Err(err) => eprintln!("[media] write_sample #{frame}: {err}"),
    }
    tokio::time::sleep(Duration::from_millis(33)).await;
  }
  Ok(())
}

async fn receive_video(track: Arc<dyn TrackRemote>) -> webrtc::error::Result<()> {
  let ssrc = track.ssrcs().await.first().copied().unwrap_or(0);
  let codec = track.codec(ssrc).await;
  println!(
    "[media] answerer: incoming {:?} track, codec={}",
    track.kind().await,
    codec.as_ref().map_or("unknown", |c| c.mime_type.as_str())
  );
  let mut packets = 0u32;
  while let Some(event) = track.poll().await {
    if let TrackRemoteEvent::OnRtpPacket(pkt) = event {
      packets += 1;
      if packets <= 3 {
        println!(
          "  RTP seq={} payload={} bytes",
          pkt.header.sequence_number,
          pkt.payload.len()
        );
      }
      if packets >= 5 {
        break;
      }
    }
  }
  println!("[media] answerer received {packets} RTP packets");
  Ok(())
}

async fn print_stats(name: &str, pc: &Arc<dyn PeerConnection>) -> webrtc::error::Result<()> {
  let report = pc.get_stats(StatsSelector::None).await?;
  println!("[{name}] stats: {} entries", report.len());
  if let Some(transport) = report.transport() {
    println!(
      "  transport: ice={:?} dtls={:?} tls_version={:?} bytes_sent={:?} bytes_recv={:?}",
      transport.ice_state,
      transport.dtls_state,
      transport.tls_version,
      transport.bytes_sent,
      transport.bytes_received
    );
  }
  for pair in report.candidate_pairs() {
    println!(
      "  ICE pair: packets_sent={:?} packets_recv={:?}",
      pair.packets_sent, pair.packets_received
    );
  }
  for dc in report.data_channels() {
    println!(
      "  data channel '{}': sent={:?} recv={:?}",
      dc.label.as_deref().unwrap_or("?"),
      dc.messages_sent,
      dc.messages_received
    );
  }
  for stream in report.outbound_rtp_streams() {
    println!(
      "  outbound RTP: packets_sent={:?} bytes_sent={:?}",
      stream.sent_rtp_stream_stats.packets_sent, stream.sent_rtp_stream_stats.bytes_sent
    );
  }
  for stream in report.inbound_rtp_streams() {
    println!(
      "  inbound RTP: packets_recv={:?} bytes_recv={:?}",
      stream.received_rtp_stream_stats.packets_received, stream.bytes_received
    );
  }
  Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
  println!("=== WebRTC 0.22.0-alpha.2 demo: two in-process peers ===\n");

  let runtime: Arc<dyn Runtime> =
    webrtc::runtime::default_runtime().ok_or("no default async runtime available")?;

  println!(
    "1) Build PeerConnection (ICE host candidates on loopback; add STUN/TURN in RTCConfiguration \
     for NAT traversal)"
  );
  let (offerer_handler, mut offerer_signals) = make_signals("offerer");
  let (answerer_handler, mut answerer_signals) = make_signals("answerer");
  let offerer = build_peer(offerer_handler, runtime.clone()).await?;
  let answerer = build_peer(answerer_handler, runtime.clone()).await?;

  let dc = offerer.create_data_channel("chat", None).await?;
  let ssrc = 0x1234_5678u32;
  let video_track = make_video_track(ssrc)?;
  let sender: Arc<dyn RtpSender> = offerer
    .add_track(video_track.clone() as Arc<dyn TrackLocal>)
    .await?;

  println!("\n2) Signaling: SDP Offer/Answer + trickle ICE");
  let offer: RTCSessionDescription = offerer.create_offer(None).await?;
  offerer.set_local_description(offer.clone()).await?;
  answerer.set_remote_description(offer).await?;
  let answer = answerer.create_answer(None).await?;
  answerer.set_local_description(answer.clone()).await?;
  offerer.set_remote_description(answer).await?;

  let pt = sender
    .get_parameters()
    .await?
    .rtp_parameters
    .codecs
    .first()
    .map(|codec| codec.payload_type)
    .ok_or("no negotiated video codec")?;

  let candidate_relay = tokio::spawn(relay_candidates(
    offerer.clone(),
    answerer.clone(),
    offerer_signals.candidates,
    answerer_signals.candidates,
  ));

  tokio::time::timeout(Duration::from_secs(10), offerer_signals.connected.recv())
    .await?
    .ok_or("offerer did not connect")?;
  tokio::time::timeout(Duration::from_secs(10), answerer_signals.connected.recv())
    .await?
    .ok_or("answerer did not connect")?;
  println!("ICE + DTLS + SCTP connected\n");

  println!("3) DataChannel: ordered reliable messaging over SCTP/DTLS");
  let offer_dc_task = tokio::spawn(run_offerer_datachannel(dc));
  let remote_dc = tokio::time::timeout(
    Duration::from_secs(10),
    answerer_signals.data_channels.recv(),
  )
  .await?
  .ok_or("no incoming data channel")?;
  let answer_dc_task = tokio::spawn(run_answerer_datachannel(remote_dc));
  tokio::time::timeout(Duration::from_secs(10), offer_dc_task).await???;
  tokio::time::timeout(Duration::from_secs(10), answer_dc_task).await???;

  println!("\n4) Media track: VP8 samples packetized into RTP and encrypted with SRTP");
  let video_task = tokio::spawn(send_video(video_track, ssrc, pt));
  let remote_track = tokio::time::timeout(Duration::from_secs(10), answerer_signals.tracks.recv())
    .await?
    .ok_or("no incoming track")?;
  let receive_task = tokio::spawn(receive_video(remote_track));
  tokio::time::timeout(Duration::from_secs(10), video_task).await???;
  tokio::time::timeout(Duration::from_secs(10), receive_task).await???;

  println!("\n5) Statistics");
  print_stats("offerer", &offerer).await?;
  print_stats("answerer", &answerer).await?;

  candidate_relay.abort();
  offerer.close().await?;
  answerer.close().await?;
  println!(
    "\nDone: WebRTC negotiated a P2P connection, exchanged data and media, and reported stats."
  );
  Ok(())
}
