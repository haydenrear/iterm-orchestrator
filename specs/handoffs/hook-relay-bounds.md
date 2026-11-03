# Handoff: hook relay bounds (issue #20)

Branch `agent/issue-20-hook-relay-bounds`. Status: PR open, not merged, not deployed.

## What changed
- **Relay** (`src/main.rs` hook_relay, `src/hooks.rs` read_payload). stdin is read on its own
  thread. The read stops at the first complete JSON value, at EOF, or at 500ms, whichever comes
  first. Bytes after the first value are dropped. The HTTP cap is 300ms (was 1.5s). Every failure
  still exits 0.
- **`POST /hook`** (`src/server.rs` hook, `Watcher::ingest_later`). The event goes on a bounded
  queue (1024). One task drains it, so events keep their arrival order. The handler replies once
  the event is ingested or after 100ms, whichever comes first. The wait keeps read-your-writes for
  callers in the usual case: the graph nodes post a hook and then read state, and user_precedence
  then calls `/send`. The queued event also survives the client disconnecting. Before this change,
  a relay timeout dropped the handler and lost the event.
- **`poll_once`** (`src/watcher.rs`). `inspect()` and `contents()` run for every pane before
  `registry.write()` is taken.

## Evidence
- `cargo test`: 85 unit tests and 2 integration tests pass. `cargo clippy --all-targets` is clean.
- `tests/hook_relay.rs` spawns the binary, writes one JSON line and holds stdin open, against a
  daemon that accepts and never replies. The relay exits 0 in about 0.6s on a debug build, and the
  POST carried the payload.
- `itermOrchestratorContainer` test graph: 18/18 nodes PASS (run 20261103-031732), including
  user.precedence and sessions.stay-bound, which post a hook and then read state at once.
- Pitfall: on macOS the first launch of a freshly linked binary takes about 1.3s (an OS scan).
  The test launches `--help` once before timing. Without that warm-up it measured about 1.7s.

## Not done / open
- Not checked against a live Codex app-server. After the user deploys, watch the Codex TUI for
  `hook timed out after 2s`. It should stop. If it continues, look at the skt and tla-spec-dev hooks.
- Remaining race (UNMODELED/hook-relay): a `/send` from another client can take the registry
  before the queue task ingests a `UserPromptSubmit`. That window is microseconds. Spawning the
  relay already takes 100ms or more, which is a larger gap, so I left the user-precedence model
  alone.
- The relay still runs `Config::load_or_init()` (file seeding) and `ps` on each hook, about 0.3s
  on a debug build. Both are cheap enough, but they are the next things to trim.
