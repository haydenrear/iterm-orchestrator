# syntax=docker/dockerfile:1.7
# orc in a Linux container with the fake iTerm backend. Used by test_graph; never touches the
# host's iTerm2. Build: docker build -t orc-test .
FROM rust:1.91-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY templates ./templates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/orc /usr/local/bin/orc

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl procps \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/orc /usr/local/bin/orc
COPY docker/config.toml /seed/config.toml
COPY docker/entrypoint.sh /usr/local/bin/entrypoint.sh
ENV ORC_HOME=/orc ORC_ITERM=fake ORC_FAKE_ITERM_DIR=/fake RUST_LOG=info
EXPOSE 47621
HEALTHCHECK --interval=2s --timeout=2s --retries=15 CMD curl -fsS http://127.0.0.1:47621/health || exit 1
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
