# syntax=docker/dockerfile:1.7
# Nisaba server image: the sync server plus the built web client, served on one port.
#
#   docker build -t nisaba-server .
#   docker run -p 8765:8765 -e NISABA_TOKEN=change-me -v nisaba-data:/data nisaba-server

# --- nisaba-core as WebAssembly, for the web client's offline index ---
# The output does not depend on the target platform, so this runs on the builder's.
FROM --platform=$BUILDPLATFORM rust:1-bookworm AS core-wasm
RUN rustup target add wasm32-unknown-unknown
# The wasm-bindgen CLI has to match the wasm-bindgen crate in Cargo.lock.
COPY crates/nisaba-core/Cargo.lock /tmp/core.lock
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    v=$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p}' /tmp/core.lock) \
 && cargo install wasm-bindgen-cli --version "$v" --locked
WORKDIR /src
COPY crates/nisaba-core crates/nisaba-core
WORKDIR /src/crates/nisaba-core
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/crates/nisaba-core/target \
    cargo build --release --locked --target wasm32-unknown-unknown --features wasm \
 && wasm-bindgen --target web --out-dir /out --out-name nisaba_core \
      target/wasm32-unknown-unknown/release/nisaba_core.wasm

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
COPY --from=core-wasm /out apps/web/src/generated/nisaba-core
RUN npm run build:bundle --workspace @nisaba/web

# --- server ---
FROM rust:1-bookworm AS server
WORKDIR /src
COPY crates/nisaba-core crates/nisaba-core
COPY crates/nisaba-server/Cargo.toml crates/nisaba-server/Cargo.lock crates/nisaba-server/
COPY crates/nisaba-server/src crates/nisaba-server/src
WORKDIR /src/crates/nisaba-server
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked     --mount=type=cache,target=/src/crates/nisaba-server/target     cargo build --release --locked --bin nisaba-server  && cp target/release/nisaba-server /usr/local/bin/

# --- runtime ---
FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --home-dir /data nisaba  && mkdir /data && chown nisaba:nisaba /data
COPY --from=server /usr/local/bin/nisaba-server /usr/local/bin/nisaba-server
COPY --from=web /src/apps/web/dist /app/web
ENV NISABA_ADDR=0.0.0.0:8765     NISABA_DATA_DIR=/data     NISABA_WEB_DIR=/app/web     RUST_LOG=nisaba_server=info
USER nisaba
VOLUME /data
EXPOSE 8765
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s CMD ["nisaba-server", "healthcheck"]
ENTRYPOINT ["nisaba-server"]
