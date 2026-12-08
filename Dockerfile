# One image with both programs: the collector (tickstream) and the API (tickstream-api).
# docker-compose.yml decides which one each container runs.

# ---- Stage 1: build (big image with the Rust compiler) ----
FROM rust:1-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY collector ./collector
COPY api ./api
COPY types ./types
COPY site ./site
COPY chart-core ./chart-core
COPY web ./web
RUN cargo build --release -p tickstream-collector -p tickstream-api

# ---- Stage 2: run (small image with only what the programs need) ----
FROM debian:bookworm-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libssl3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/release/tickstream /usr/local/bin/tickstream
COPY --from=builder /app/target/release/tickstream-api /usr/local/bin/tickstream-api
CMD ["tickstream"]
