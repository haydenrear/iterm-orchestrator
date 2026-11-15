# Handoff: Codex idle reads (issue #32, related #31)

Branch `agent/issue-32-codex-idle-reads`, PR #33 (not merged). **Deployed from this branch on
2026-11-15 07:05Z at the user's request:** `cargo build --release` here, installed to
`~/.skill-manager/bin/cli/iterm-orchestrator` (previous binary kept as `iterm-orchestrator.pre-pr33`),
`launchctl kickstart -k gui/$UID/com.iterm-orchestrator.daemon`. Three of four Codex tabs rebound
within 9 s; `6AE33E40` has no readable cwd (`rtd info error`), so it can't bind (it was bound
in memory before the restart). A plugin reinstall/sync builds `main` and would drop this fix until
#33 merges.

## What changed
- `codex::Tracker` (watcher-owned) now tracks open Codex tabs (`tabs`, set in `sync`, removed by
  `leave`/`forget`; the watcher calls `leave` for any polled pane whose provider is not Codex).
  - **No Codex tab → `threads()` returns the cache, no disk access at all.**
  - Live homes: the default home (`~/.codex`/`CODEX_HOME`), `home_above(cwd)` of each tab (looked
    up when the tab appears or its cwd changes, and again each refresh while the tab is unbound),
    the home of each tab's bound thread (from its rollout path), and running app-server homes
    from `ps`, run **only** when a tab appears or changes cwd. Tracked projects' `.codex` homes are
    no longer read live (no `tracked_dirs()` in the tracker).
  - Per home a `Stamp` (state db path + mtime/size of the db and of a non-empty `-wal`) is taken
    before each read and kept only if equal after it; an equal stamp at the next 10 s refresh skips
    the open. The home dir's mtime gates re-running `state_db` (a new `state_<n>.sqlite`). Homes
    with no state db (older Codex, the container) are rescanned every refresh as before.
- `codex::threads_from_db` (all readers, live and on demand) first reads with
  `file:...?mode=ro&readonly_shm=1`: SQLite maps the `-shm` read-only and writes nothing. With no
  other process on the db it reads the WAL privately (`walBeginShmUnreliable`); with Codex holding
  it, it locks an existing read mark at or below the last frame and still reads up to that frame
  (`walTryBeginRead`), so the result is current. Only on error (no `-shm`,
  `SQLITE_READONLY_CANTINIT`) does it fall back to an ordinary read-only open. `immutable=1` is not
  used. (A first draft gated the quiet read on the wal-index header and an `F_GETLK` probe on the
  premise that it could be stale; the independent review showed it can't, and that guard only added
  read-mark writes, so it was removed along with the `libc` dependency.)
- `leave` keeps the per-home index, so a Codex child briefly holding the foreground doesn't cost a
  full re-read (review finding).
- The writes `fs_usage` showed (4 KB + 28 KB per db per refresh) were the ordinary read-only open
  being the only connection: it truncates the `-shm` (to 3 bytes) and rebuilds the 32 KiB
  wal-index (`unixLockSharedMemory`).
- A db with no `-shm` at all (bundled SQLite deletes it on last close; Codex homes seen here keep
  theirs): the quiet open fails without creating anything, and the ordinary open then creates an
  empty `-wal` and the `-shm` once. An empty WAL counts as absent in the stamp, so that is one read.
- Unchanged on-demand readers: `project_transcripts`, `agent::read_dirs`, `doctor` still use
  `codex_homes(tracked)` (doctor's wording now says those are read on demand).

## Verified
- `cargo test`: 99 unit + 2 integration pass; `cargo clippy --all-targets` clean.
- New tests (mutation-checked: dropping `leave`, dropping the stamp gate, or dropping
  `readonly_shm` each turn a test red):
  - `watcher::tests::polls_read_codex_homes_only_while_a_codex_tab_is_open` (through `apply_poll`)
  - `codex::tests::an_unchanged_state_db_is_not_reopened`
  - `codex::tests::an_idle_state_db_is_read_without_writing_its_shm`
  - `codex::tests::a_live_state_db_read_always_sees_the_last_commit` (writer = `sqlite3` child
    process; each commit seen with `-shm` bytes unchanged; skips if `sqlite3` is not on PATH,
    which likely includes Linux CI)
- Docker graph `itermOrchestratorContainer`: PASSED 18/18 (run 20261115-062128 on the first draft; run 20261115-062740 on the final code), including
  `iterm-orchestrator.codex.tracked` (Linux build, rollout-scan path).

## Not verified (needs the user)
- The issue's acceptance with `sudo fs_usage -f diskio` against the deployed daemon: 5 min with no
  Codex tab (expect nothing on `.codex/state_*`), then one idle Codex tab (expect stats only; an
  open only after Codex writes).

## Open / next
- #31 (2.8 TB written) is mostly the daemon's own sqlite (`upsert_pane` per poll); this change
  only removes the Codex part.
- A tab whose Codex runs with a `CODEX_HOME` that is neither above its cwd, nor `~/.codex`, nor a
  running app-server's home (with `sessions/`) at the moment the tab appeared, binds only after its
  cwd changes or the tab reappears. The old 60 s rediscovery would eventually have found it; the
  issue asked for this trade-off (#32 point 5).
- Homes on filesystems with coarse mtimes (HFS+, some network mounts) can miss a same-size WAL
  rewrite within one tick until the next commit; APFS and ext4 are nanosecond.
