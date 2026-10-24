# syntax=docker/dockerfile:1.7
# iterm-orchestrator in a Linux container with the fake iTerm backend. Used by test_graph; never touches the
# host's iTerm2. Build: docker build -t iterm-orchestrator-test .
FROM rust:1.91-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY templates ./templates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked && cp target/release/iterm-orchestrator /usr/local/bin/iterm-orchestrator

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl procps git \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/iterm-orchestrator /usr/local/bin/iterm-orchestrator
COPY docker/config.toml /seed/config.toml
COPY docker/fake-agent.sh docker/fake-query.sh /seed/
COPY docker/entrypoint.sh /usr/local/bin/entrypoint.sh
ENV ITERM_ORCHESTRATOR_HOME=/iterm-orchestrator ITERM_ORCHESTRATOR_ITERM=fake ITERM_ORCHESTRATOR_FAKE_ITERM_DIR=/fake \
    ITERM_ORCHESTRATOR_CLAUDE_PROJECTS=/claude-projects ITERM_ORCHESTRATOR_CODEX_SESSIONS=/codex-sessions \
    GIT_TERMINAL_PROMPT=0 RUST_LOG=info
EXPOSE 47621
HEALTHCHECK --interval=2s --timeout=2s --retries=15 CMD curl -fsS http://127.0.0.1:47621/health || exit 1
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
