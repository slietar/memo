# syntax=docker/dockerfile:1
#
# Multi-arch build (amd64 + arm64). Both build stages run on the build
# machine's own architecture; Rust cross-compiles via tonistiigi/xx, so no
# slow QEMU emulation is needed:
#
#   docker buildx build --platform linux/amd64,linux/arm64 -t memo .

ARG RUST_VERSION=1.97
ARG NODE_VERSION=22

# ---- frontend: architecture-independent static files
FROM --platform=$BUILDPLATFORM node:${NODE_VERSION}-bookworm-slim AS frontend
WORKDIR /src
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci
COPY frontend/ ./
RUN npm run build

# ---- backend: cross-compiled for $TARGETPLATFORM
FROM --platform=$BUILDPLATFORM tonistiigi/xx:1.6.1 AS xx
FROM --platform=$BUILDPLATFORM rust:${RUST_VERSION}-bookworm AS backend
COPY --from=xx / /
RUN apt-get update && apt-get install -y --no-install-recommends clang lld cmake \
    && rm -rf /var/lib/apt/lists/*
ARG TARGETPLATFORM
RUN xx-apt-get install -y --no-install-recommends gcc g++ libc6-dev
WORKDIR /src
COPY backend/ ./
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,id=memo-target-$TARGETPLATFORM,sharing=locked \
    xx-cargo build --release --locked \
    && xx-verify ./target/$(xx-cargo --print-target-triple)/release/memo-server \
    && cp ./target/$(xx-cargo --print-target-triple)/release/memo-server /memo-server

# ---- runtime
FROM debian:bookworm-slim
# ssh is used to fetch repos with deploy keys; tini reaps those processes.
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates openssh-client tini \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --create-home --home-dir /home/memo --uid 10001 memo \
    && mkdir /data && chown memo:memo /data
COPY --from=backend /memo-server /usr/local/bin/memo-server
COPY --from=frontend /src/dist /app/static

ENV MEMO_DATA_DIR=/data \
    MEMO_LISTEN=0.0.0.0:3000 \
    MEMO_STATIC_DIR=/app/static
USER memo
VOLUME /data
EXPOSE 3000
ENTRYPOINT ["tini", "--", "memo-server"]
CMD ["serve"]
