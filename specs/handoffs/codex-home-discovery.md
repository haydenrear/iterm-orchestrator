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
  - `Tracker::threads`: tracked dirs plus every Codex tab cwd it has seen. A new cwd that holds `.codex/sessions`
    forces a re-read.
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

## Open / next
- After deploy, confirm `list_panes` shows `agent_session_id` 01a198e7 for 19BB11B7.
- Ticket worktrees that nobody tracks and that have no open tab are only found through a running app-server's
  executable path. If that daemon exits, register the worktree, or let the project tracker pick it up.
