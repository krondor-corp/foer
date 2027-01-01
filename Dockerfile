# The server image: foer-app, the API, the worker and the public blog in one
# binary. Published by .github/workflows/images.yml.

FROM rust:1-slim AS builder

WORKDIR /build

RUN apt-get update && apt-get install -y pkg-config libssl-dev && rm -rf /var/lib/apt/lists/*

# apalis checks its SQL at compile time from its saved query data, not
# against a database (bin/config sets the same for local builds).
ENV SQLX_OFFLINE=true

COPY Cargo.toml Cargo.lock ./
COPY crates crates

RUN cargo build --release --locked --bin foer-app

FROM debian:trixie-slim

RUN apt-get update && \
    apt-get install -y --no-install-recommends openssl ca-certificates && \
    apt-get clean -y && \
    rm -rf /var/lib/apt/lists/*

COPY --from=builder /build/target/release/foer-app /usr/local/bin/foer-app

WORKDIR /app

# Everything else is read from the environment: see "Configuration" in
# README.md. DATABASE_URL is required.
ENV LISTEN_ADDRESS=0.0.0.0:3000

EXPOSE 3000

CMD ["foer-app"]
