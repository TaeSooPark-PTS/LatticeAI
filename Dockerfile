# syntax=docker/dockerfile:1.7

FROM node:22-slim@sha256:be979e5523c76fa4d5ca4ebd3099078f220aa47ec39c48ad5b5df9314debd6eb AS frontend-builder

WORKDIR /build
COPY package.json package-lock.json vite.config.mts postcss.config.cjs tsconfig.json ./
COPY frontend/ ./frontend/
COPY rust/fixtures/openapi/ ./rust/fixtures/openapi/
COPY scripts/prepare_checkout.mjs scripts/compose_openapi.mjs scripts/generate_openapi_types.mjs ./scripts/
COPY scripts/build_frontend_assets.mjs ./scripts/build_frontend_assets.mjs
COPY scripts/postinstall.mjs ./scripts/postinstall.mjs
COPY scripts/host_assets.cjs ./scripts/host_assets.cjs
COPY static/ ./static/
RUN LTCAI_SKIP_POSTINSTALL=1 npm ci --no-audit --no-fund && npm run build:assets

FROM rust:1.100-slim-trixie@sha256:331d9dba6516301a0f22f629a544e74d4ae0e331fc8c2f7dd2a035050712bb95 AS host-builder

WORKDIR /build/rust
RUN apt-get update && apt-get install -y --no-install-recommends \
    pkg-config libssl-dev libstdc++-14-dev ca-certificates cmake make perl clang libclang-dev g++ \
    && rm -rf /var/lib/apt/lists/*

COPY rust/ ./
RUN cargo build --locked --profile dist-small -p lattice-egress --bin lattice-egressd \
    && LATTICE_EGRESSD_SHA256="$(sha256sum target/dist-small/lattice-egressd | cut -d' ' -f1)" \
    cargo build --release --locked -p lattice-host

FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS runtime

ENV LATTICEAI_PORT=4825 \
    LATTICEAI_DATA_DIR=/data \
    LATTICEAI_AGENT_ROOT=/data/agent_workspace \
    LATTICEAI_BIND=0.0.0.0 \
    LATTICEAI_REQUIRE_AUTH=true \
    LATTICEAI_WORKER_MODE=disabled

WORKDIR /app

RUN apt-get update && apt-get install -y --no-install-recommends \
    curl ca-certificates libstdc++6 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 lattice \
    && useradd --uid 10001 --gid lattice --create-home --shell /usr/sbin/nologin lattice \
    && mkdir -p /data/agent_workspace \
    && chown -R lattice:lattice /data /app

COPY --from=host-builder --chown=lattice:lattice /build/rust/target/release/lattice-host /usr/local/bin/lattice-host
COPY --from=host-builder /build/rust/target/dist-small/lattice-egressd /usr/local/bin/lattice-egressd
COPY --chown=lattice:lattice --from=frontend-builder /build/static/ ./static/
COPY --chown=lattice:lattice skills/ ./skills/
COPY --chown=lattice:lattice plugins/ ./plugins/

USER lattice
VOLUME ["/data"]
EXPOSE 4825

HEALTHCHECK --interval=30s --timeout=5s --start-period=20s --retries=3 \
    CMD curl -fsS http://127.0.0.1:4825/health || exit 1

# The image carries only the native host: no Python interpreter and no MLX worker
# (MLX needs Apple Silicon). It listens on all interfaces so `docker run -p 4825:4825`
# works, and LATTICEAI_REQUIRE_AUTH=true keeps every API route behind sign-in.
CMD ["lattice-host", "--port", "4825"]
