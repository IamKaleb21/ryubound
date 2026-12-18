# syntax=docker/dockerfile:1

# Build context is the `rust/` workspace root:
#   docker build -f ryu-relay/deploy/Dockerfile -t ryubound-relay rust/
# (compose.yml in this directory already points there).

FROM rust:1-bookworm AS build
WORKDIR /src

# The workspace manifests and lockfile resolve every member and the vendored retro-rs patch, so all
# of them are needed even though only ryu-relay is built.
COPY Cargo.toml Cargo.lock ./
COPY ryu-relay ryu-relay
COPY ryu-core ryu-core
COPY ryu-desktop ryu-desktop
COPY vendor vendor

RUN cargo build --release --locked -p ryu-relay

FROM debian:bookworm-slim AS runtime
RUN useradd --system --uid 10001 --home-dir /nonexistent --shell /usr/sbin/nologin ryubound
COPY --from=build /src/target/release/ryu-relay /usr/local/bin/ryu-relay

USER ryubound
EXPOSE 7878

# The relay binds 0.0.0.0:7878 by default; the flag is explicit so a future default cannot move it.
CMD ["/usr/local/bin/ryu-relay", "--bind", "0.0.0.0:7878"]

# Cheap self-check without extra packages: bash's /dev/tcp fetches GET / and expects a 200.
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s --retries=3 \
    CMD bash -c 'exec 3<>/dev/tcp/127.0.0.1/7878 && printf "GET / HTTP/1.0\r\nHost: localhost\r\n\r\n" >&3 && head -n 1 <&3 | grep -q 200'
