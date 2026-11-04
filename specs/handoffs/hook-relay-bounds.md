# Handoff: hook relay bounds (issue #20)

Branch `agent/issue-20-hook-relay-bounds`, PR #24. Status: open, not merged, not deployed. The
owner's review on 431ad84 is addressed in the follow-up commit (see "Review of 431ad84" below).

## What changed
- **Relay** (`src/main.rs` hook_relay, `src/hooks.rs` read_payload). stdin is read on its own
  thread. The read stops at the first complete JSON value, at EOF, or at 500ms, whichever comes
  first. It re-parses only when a chunk holds a `}` or `]`, so a large payload is parsed a few
  times rather than once per chunk. Bytes after the first value are dropped. The HTTP cap is
  300ms (was 1.5s). Every failure still exits 0.
- **`POST /hook`** (`src/server.rs` hook, `Watcher::ingest_later`). The event goes on a bounded
  queue (1024). One task drains it, so events keep their arrival order. The handler replies once
  the event is ingested or after 100ms, whichever comes first. The wait keeps read-your-writes for
  callers in the usual case. The queued event also survives the client disconnecting; before, a
  relay timeout dropped the handler and lost the event. When a payload arrives as text rather than
  JSON (the relay hit its stdin deadline), the daemon logs a warning.
- **User-precedence guard** (`Watcher::writable`). Before it reads the registry, it sends a
  barrier through the hook queue and waits up to 1s for it. A `UserPromptSubmit` that was posted
  first but is still queued is therefore seen before `/send` decides the user is quiet.
- **Poll** (`src/watcher.rs`). `poll_once` = `probe()` (list, `inspect`, `contents` for every pane,
  with no lock; each pane records when its screen was read) + `apply_poll()` (under
  `registry.write()`). When a prompt is ingested after a pane's screen was read, the completion
  text on that screen is ignored: it belongs to the previous turn. Other hooks don't suppress a
  completion.

## Review of 431ad84 (PR comment), resolution
1. Stale screen applied after a newer hook -> Completed during a new turn. Fixed as above, scoped
   to prompts only. Suppressing on *any* hook would also swallow a real completion when a Stop or
   PostToolUse lands during the probe, because `observe` has already consumed those lines.
   Pinned by `a_prompt_after_the_screen_read_wins_over_its_completion_text` (three cases; the test
   fails if the guard is removed).
2. `/send` racing a backed-up queue. Fixed with the barrier. Pinned by
   `the_write_guard_sees_a_prompt_still_queued_behind_another_hook` (fails without the barrier).
3. O(n^2) re-parse. Fixed (bracket check); the daemon now warns on a non-JSON payload.
4. The timing test bound is now 1.5s.
- Nit: a comment now notes the drain task lives for the whole process.

## Second review (independent agent, on eccb83e), resolution
Verdict: merge after one fix. All three findings were taken.
1. **`read_payload` was still quadratic, and the deadline was not checked while parsing.** A
   4 MB payload took 2.25s in a release build, past Codex's budget. The relay now uses
   `JsonEnd`, a byte scanner that tracks bracket depth and string/escape state, so each byte is
   looked at once. The deadline is checked before each chunk. Pinned by
   `a_large_chunked_payload_is_read_whole_and_fast` (4 MB in 16 KB writes; the old code took 10s
   in a debug build).
2. **Synthetic Codex events from a poll could overtake queued real hooks.** They now go through
   the hook queue (`ingest_in_order`; it ingests directly if the queue is full). Pinned by
   `synthetic_codex_events_do_not_overtake_queued_hooks`. The first version of that test did not
   fail with the old code; it needed a second hook at the head of the queue.
3. **The barrier is best-effort.** Documented on `hooks_settled`.

## Evidence
- `cargo test`: 90 unit tests and 2 integration tests pass. `cargo clippy --all-targets` is clean.
- `tests/hook_relay.rs`: spawns the binary, writes one JSON line, holds stdin open, against a
  daemon that never replies. The relay exits 0 in about 0.6s (debug build), and the POST carried
  the payload.
- Manual loop (2026-11-03): a scratch daemon on the host (fake iTerm, port 47697, scratch home,
  `/usr/bin/true` agent), driven through the real relay binary and HTTP:
  - Stdin held open, 20 runs: p50 0.126s, max 0.129s, 20/20 recorded.
  - Stdin closed, 10 runs: p50 0.125s, 10/10 recorded.
  - Daemon down: exits 0 in 0.28s.
  - Slow writer (half the payload, then a 700ms pause): the relay gives up and the daemon logs
    the non-JSON warning.
  - 300 concurrent POSTs: p50 18ms, max 31ms, 300/300 recorded.
  - Prompt hook then an immediate `/send`: refused.
  - Payloads of 0.5, 1.5 and 1.9 MB: the relay exits in under 0.2s with stdin held open.
- `itermOrchestratorContainer` test graph: 18/18 PASS, both before and after the review fixes.
- Pitfall: on macOS the first launch of a freshly linked binary takes about 1.3s (an OS scan).
  The test launches `--help` once before timing.

## Not done / open
- Not checked against a live Codex app-server. After the user deploys, watch the Codex TUI for
  `hook timed out after 2s`. It should stop. If it doesn't, look at the skt and tla-spec-dev hooks.
- **Pre-existing, not from this PR:** `POST /hook` returns 413 for bodies over 2 MB (axum's
  default `DefaultBodyLimit`; `main` has the same limit). A PostToolUse with a huge
  `tool_response` is silently lost. Fixing it, by raising the limit for `/hook` or having the
  relay drop `tool_response` beyond a cap, is a separate issue.
- The barrier waits at most 1s. If a poll holds the registry longer than that, a prompt queued
  behind another event can still lose the race. Hooks still in a relay that hasn't POSTed yet are
  never ordered against `/send` (they weren't before either).
- `Internal.tla` still models Poll as atomic (see the attribution `anchor_note`).
- The relay still runs `Config::load_or_init()` (file seeding) and `ps` on every hook, about 0.1s
  warm. These are the next things to trim.
