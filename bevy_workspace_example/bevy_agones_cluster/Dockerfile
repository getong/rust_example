FROM rust:1-trixie AS builder

RUN apt-get update \
  && apt-get install -y --no-install-recommends protobuf-compiler \
  && rm -rf /var/lib/apt/lists/*

WORKDIR /workspace
COPY . .
RUN cargo build --locked --release -p bevy_agones_cluster --bin cluster-server

FROM debian:trixie-slim

RUN useradd --system --uid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin game
COPY --from=builder /workspace/target/release/cluster-server /usr/local/bin/cluster-server
USER 10001:10001
ENV GAME_BIND=0.0.0.0:7777
EXPOSE 7777/udp
ENTRYPOINT ["/usr/local/bin/cluster-server"]
