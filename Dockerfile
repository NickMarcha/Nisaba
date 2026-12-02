# syntax=docker/dockerfile:1.7
# Nisaba server image: the sync server plus the built web client, served on one port.
#
#   docker build -t nisaba-server .
#   docker run -p 8765:8765 -e NISABA_TOKEN=change-me -v nisaba-data:/data nisaba-server

# --- web client ---
FROM node:22-bookworm-slim AS web
WORKDIR /src
COPY package.json package-lock.json ./
COPY apps/web/package.json apps/web/
COPY apps/desktop/package.json apps/desktop/
COPY packages/core/package.json packages/core/
COPY packages/ui/package.json packages/ui/
COPY packages/logger/package.json packages/logger/
RUN npm ci --workspace @nisaba/web --include-workspace-root --no-audit --no-fund
COPY packages packages
COPY apps/web apps/web
RUN npm run build --workspace @nisaba/web

# --- sync server ---
FROM rust:1-bookworm AS server
WORKDIR /src/apps/sync-server
COPY apps/sync-server/Cargo.toml apps/sync-server/Cargo.lock ./
COPY apps/sync-server/src src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/apps/sync-server/target \
    cargo build --release --locked \
 && cp target/release/nisaba-sync-server /usr/local/bin/

# --- runtime ---
FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data nisaba \
 && mkdir /data && chown nisaba:nisaba /data
COPY --from=server /usr/local/bin/nisaba-sync-server /usr/local/bin/nisaba-sync-server
COPY --from=web /src/apps/web/dist /app/web
ENV NISABA_SYNC_ADDR=0.0.0.0:8765 \
    NISABA_SYNC_DB=/data/sync.db \
    NISABA_WEB_DIR=/app/web \
    RUST_LOG=nisaba_sync_server=info
USER nisaba
VOLUME /data
EXPOSE 8765
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s CMD ["nisaba-sync-server", "healthcheck"]
ENTRYPOINT ["nisaba-sync-server"]
