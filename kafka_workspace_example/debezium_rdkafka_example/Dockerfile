FROM rust:1-slim-bookworm AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake g++ make pkg-config zlib1g-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --locked --release

FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libgcc-s1 zlib1g \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/release/debezium_rdkafka_example /usr/local/bin/cdc-consumer
USER 10001:10001
ENTRYPOINT ["cdc-consumer"]
