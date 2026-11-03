# Handoff: Codex home discovery (issue #22)

Branch `agent/issue-22-codex-home-discovery`. Not deployed: the running daemon still reads only `~/.codex`
until the user merges, installs and restarts it.

## What changed
- `codex::codex_homes(dirs)` returns `~/.codex` (or `ITERM_ORCHESTRATOR_CODEX_HOME`/`CODEX_HOME`) first. Then
  `<dir>/.codex` for each dir that has a `sessions/` directory. Then the home of each running Codex process,
  taken from its executable path (`<home>/.codex/packages/...`) with one `ps -axo command=`. No process
  environment is read.
- `codex::user_threads_in(homes, since)` merges the homes' thread indexes (state db, or a rollout scan
  without one) by thread id. Thread ids come from `session_meta.id`.
- Rollout scans now also skip `parent_thread_id` / `source.subagent` sessions (#19 semantics). The state-db
  path already filtered `agent_path` and `thread_source != user` (subagents, guardian reviews).
- Callers:
  - `Tracker::threads`: re-reads threads every 10 s from a cached home list. The home list is rediscovered
    every 60 s (projects, worktrees, `ps`), and also at once when a Codex tab's cwd or one of its ancestors
    holds a home not read yet (`codex::home_above`). Tab homes are kept only while they exist.
  - `project_transcripts`: the project's roots and worktrees. `search_project` and `prs` go through it.
  - `agent::read_dirs`: `--add-dir` for each home's sessions.
  - `doctor`: lists the extra homes.
- `read_transcript` resolves through the pane/session binding, so it is fixed once the tab binds.

## Verified
- `cargo test`: 85 pass. `cargo clippy --all-targets`: clean.
- Read-only live check (a temporary ignored test, since removed): `project_transcripts` for effectful-learning
  (48h) lists `01a198e7-5a62-7c93-a8fd-aa3dc987af7c` from
  `/Volumes/dev/effectful-learning-epic-10/.codex/sessions/2026/11/01/`. A fresh `Tracker` binds pane
  `19BB11B7` (cwd `/Volumes/dev/effectful-learning-epic-10`) to it.
- Not run: the `itermOrchestratorContainer` test graph. It has one Codex home, so it can't exercise this.

## Review follow-up (PR #23 review comment, all 5 findings addressed)
1. Cost: homes are cached for 60 s. Only threads are re-read every 10 s.
2. Executable paths with spaces: the home is taken from the whole `ps` line, up to `/.codex/packages/`. It
   must be absolute and have `sessions/`.
3. A tab cwd in a subdirectory: `home_above` walks the ancestors.
4. The cwd list grew forever: it's replaced by `tab_homes`, which is pruned when a home disappears.
5. Tests: "the latest update wins" runs with both home orders. The project test uses `homes_from` and no
   `ps`/env.

## Manual test (2026-11-03, scratch daemon)
Built from this branch, with `ITERM_ORCHESTRATOR_HOME`, the fake iTerm backend and `ITERM_ORCHESTRATOR_CODEX_HOME`
pointing at an empty scratch dir. Port 47699, agent `/usr/bin/true`, contact to a file. Real projects: the
effectful-learning record with `github` removed. Results:
- Pane 19BB11B7 (cwd epic-10) bound to 01a198e7. Its transcript is the epic-10 home rollout.
- Untracked worktree (path with a space), tab in `crates/x`: bound through `home_above`.
- A worktree home created after startup: its tab bound within 4 s.
- `project/transcripts` 30d: from the epic-10 home it lists only 01a198e7. That home's db has 78 guardian_review
  and 33 subagent threads, and none of them is listed.
- `transcript` by session id and by pane, and `project/search`, all resolve to the epic-10 rollout.
- Appending `user_message` + `task_complete` to a tab's rollout moved its session to `stopped` with a stop
  recorded.
- The real daemon (pid 1228), `~/.iterm-orchestrator`, the main checkout and epic-10 were untouched. The scratch
  daemon was stopped.

## Open / next
- After deploy, confirm `list_panes` shows `agent_session_id` 01a198e7 for 19BB11B7.
- A ticket worktree that nobody tracks and that has no open Codex tab is found only through a running
  app-server's executable path. If that daemon exits, its sessions show up again once the worktree is tracked
  or a tab opens there.
