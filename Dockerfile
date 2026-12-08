FROM rust:1.85-slim-bookworm AS builder

WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates/protocol ./crates/protocol
COPY crates/server ./crates/server
COPY crates/client/Cargo.toml ./crates/client/Cargo.toml
RUN mkdir -p crates/client/src && echo "fn main() {}" > crates/client/src/main.rs

RUN cargo build --release -p d-remote-server

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=builder /app/target/release/d-remote-server /usr/local/bin/d-remote-server

EXPOSE 7443 7444
ENTRYPOINT ["/usr/local/bin/d-remote-server"]
CMD ["--signaling-addr", "0.0.0.0:7443", "--relay-addr", "0.0.0.0:7444"]
