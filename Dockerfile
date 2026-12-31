# syntax=docker/dockerfile:1

# ---- build stage ------------------------------------------------------------
FROM rust:1.100-slim-bookworm AS build
WORKDIR /app
RUN apt-get update \
 && apt-get install -y --no-install-recommends git ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

# ---- runtime stage ----------------------------------------------------------
FROM debian:bookworm-slim AS runtime
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 app \
 && useradd --system --uid 10001 --gid app --home-dir /home/app --create-home --shell /usr/sbin/nologin app
COPY --from=build /app/target/release/seer /usr/local/bin/seer
ENV BIND_HOST=0.0.0.0 \
    PORT=8797 \
    DOCKER_PROXY_URL=http://dockerproxy:2375 \
    PUBLIC_BASE_URL=http://192.0.2.10:8797
USER 10001:10001
EXPOSE 8797
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 CMD ["seer", "healthcheck"]
ENTRYPOINT ["seer"]
CMD ["serve"]
