# Handoff: --add-dir trust filter (issue #35)

Branch `fix-35-add-dir-trust`. Not deployed: the running daemon was not rebuilt, reinstalled or restarted.

## What changed
- New `src/trust.rs`. `partition(dirs, trusted)` splits a run's add-dirs into the ones to pass and the
  ones left out. Both lists are sorted and deduplicated, and missing folders are dropped from both.
  The walk starts at the folder and goes up: the first trusted folder keeps it. A folder with its own
  `.git` (dir or file: nested repo, linked worktree, submodule) that is not itself trusted stops the
  walk, and the folder is left out.
- Trusted means `hasTrustDialogAccepted: true` in `~/.claude.json` (`$CLAUDE_CONFIG_DIR` honoured), or
  an interactive Claude Code transcript (`"entrypoint":"cli"` in the first 50 lines) for that folder.
  The second rule covers the `src/main.rs` note that newer Claude Code no longer sets the flag
  (`~/.iterm-orchestrator` itself is `false` in the flag yet runs fine). The transcript check moved
  from `main.rs` to `trust.rs` and now reads only 50 lines through a BufReader, not whole files.
  `doctor` uses it.
- **The daemon only reads `~/.claude.json`. It never writes it.**
- `agent::trusted_add_dirs` (called from `claude_session_flags`, once per launch): logs each folder
  left out at info, records one `untrusted_add_dirs` event ("<label>: a, b"), and returns the list.
  `run_once` appends `trust::skipped_note` to the task on stdin. The Remote Control tab appends it to
  the task file in `agent/runs/`. Either way the orchestrator sees the list and can report it.
- `build_command` now returns a third value, the skipped folders.

## Observations
- `/` is `hasTrustDialogAccepted: true` on this host, so "under a trusted root" holds almost
  everywhere. In practice the git boundary is what decides.
- Read-only probe on 2026-12-02 (`partition_live(read_dirs())`): 31 kept, 4 left out:
  `agent-court-epic-trace-engine`, `hyper-experiments-skill/.skill-manager/plugins/tla-spec-dev`
  (the incident folder), `meta-harness/.skill-manager/skills/tracing-observability`, `tla-spec-dev-wsa`.
  Several worktrees the issue counted as untrusted are kept because they have interactive transcripts.

## Open
- Whether Claude Code really treats an ancestor's trust as covering a non-repo subfolder for
  `--add-dir`, and whether an interactive transcript alone is enough, is inferred, not tested
  against Claude Code. Watch the next scheduled runs after deploy for any trust stall.
- The program model was not changed: the agent's command line is outside `Internal.tla`
  (attribution row `ITO-HOST-ADD-DIR-TRUST`, `UNMODELED/agent-launch`).

## Update 2026-12-03 (review of #38)
- The transcript rule is gone. Claude Code 2.1.335 (read from the binary: `uUn`/`FT`/`NT`) never reads
  transcripts. It keys a repository's trust by its canonical root, so a linked worktree of a trusted repo
  is trusted. `trust.rs` now follows the worktree's `.git` -> `gitdir` -> `commondir` to the main repo, and
  resolves symlinks first. The walk to the git boundary was already right.
- `~/.iterm-orchestrator` passes with `hasTrustDialogAccepted: false` because it is not a git repo and `/`
  is trusted on this host (the walk), not because of a transcript.
- Read-only probe 2026-12-03: 33 kept, 2 left out (`hyper-experiments-skill/.skill-manager/plugins/tla-spec-dev`,
  `meta-harness/.skill-manager/skills/tracing-observability`). It matches an emulation of Claude Code's rule
  folder for folder. `tla-spec-dev-wsa` (worktree of a trusted repo, no transcript) is now kept.
