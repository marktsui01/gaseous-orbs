# --- Stage 1: Build release Rust server ---
FROM rust:1-bookworm AS builder
WORKDIR /build
# Pin the exact Rust version from rust-toolchain.toml in its own cached layer
# so Fly builds match local dev and CI even before Docker Hub publishes a new tag.
COPY rust-toolchain.toml ./
RUN rustc --version
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --locked --release --bin server

# --- Stage 2: Minimal Debian runtime ---
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates tini sqlite3 \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 1000 app

WORKDIR /app
COPY --from=builder /build/target/release/server /app/server
COPY --chown=app:app web /app/web
RUN chmod -R u+rwX,go+rX /app/web

ENV STARS_ADDR=0.0.0.0:8080
ENV STARS_DB_PATH=/data/stars.db
ENV STARS_WEB_DIR=/app/web

EXPOSE 8080
# Ensure mounted Fly volume `/data` is writable by non-root `app`, then drop privileges
ENTRYPOINT ["/usr/bin/tini", "-s", "--", "/bin/sh", "-c", "mkdir -p /data && chown -R app:app /data && exec /usr/sbin/runuser -u app -- \"$@\"", "--"]
CMD ["/app/server"]
