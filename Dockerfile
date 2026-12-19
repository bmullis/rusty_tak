# syntax=docker/dockerfile:1

# Stage 1: Build the frozen browser map & Operator Admin Console static assets.
FROM node:24-bookworm-slim AS frontend

WORKDIR /src/tools/browser-map

RUN npm install --global pnpm@12.5.1

COPY tools/browser-map/package.json tools/browser-map/pnpm-lock.yaml tools/browser-map/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile --ignore-scripts

COPY tools/browser-map/tsconfig.json tools/browser-map/index.html ./
COPY tools/browser-map/*.ts tools/browser-map/*.css ./
RUN pnpm build

# Stage 2: Build the locked release rusty-tak binary matching rust-toolchain.toml (1.94.1).
FROM rust:1.94.1-slim-bookworm AS builder

WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY src ./src

RUN cargo build --release --locked --bin rusty-tak

# Stage 3: Minimal non-root runtime image with zero embedded secrets or certificates.
FROM debian:bookworm-slim AS runtime

LABEL org.opencontainers.image.title="Rusty TAK" \
      org.opencontainers.image.description="Lightweight mTLS CoT XML & TAK Protocol v1 server with browser map and Operator Admin Console" \
      org.opencontainers.image.source="https://github.com/bmullis/rusty_tak" \
      org.opencontainers.image.licenses="MIT OR Apache-2.0"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 --system rusty-tak \
    && useradd --uid 10001 --gid 10001 --system --no-create-home --home-dir /var/lib/rusty-tak --shell /usr/sbin/nologin rusty-tak \
    && install -d -m 0750 -o rusty-tak -g rusty-tak /etc/rusty-tak/certs /var/lib/rusty-tak \
    && install -d -m 0755 /usr/share/rusty-tak/map-assets

COPY --from=builder --chmod=0755 /src/target/release/rusty-tak /usr/local/bin/rusty-tak
COPY --from=frontend /src/tools/browser-map/dist/ /usr/share/rusty-tak/map-assets/

ENV RUSTY_TAK_HEALTH_URL="http://127.0.0.1:8090/readyz"

VOLUME ["/etc/rusty-tak/certs", "/var/lib/rusty-tak"]

EXPOSE 8089 8443 8444

USER 10001:10001
WORKDIR /var/lib/rusty-tak

HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD ["sh", "-c", "curl --fail --silent --max-time 3 \"$RUSTY_TAK_HEALTH_URL\" >/dev/null"]

ENTRYPOINT ["/usr/local/bin/rusty-tak"]
