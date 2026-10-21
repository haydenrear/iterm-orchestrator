# iterm-orchestrator (`orc`)

One daemon that watches every iTerm2 pane on this Mac, knows which agent is in it
(Claude Code, Codex, Gemini, or a plain shell), answers questions about all of them,
keeps the end-of-session invariants that agents forget, and recovers the machine when
Docker or iTerm2 wedge. The user always takes precedence: `orc` never types into a pane
that is busy or that you touched in the last two minutes.

Written in Rust. No tmux, no ACP: iTerm2 is driven through its AppleScript dictionary
(`osascript`), agents report in through their own hook systems, and the thinking is done
by driving `claude -p` headless so your existing login is reused.

## What it does

| Need | Mechanism |
|---|---|
| Know what every terminal is doing | Polls iTerm2 every 3 s: session name, tty, `is processing`, `is at shell prompt`, screen contents, foreground process and its cwd. |
| Know *which agent* and *which session* | Title suffix `(claude)` / `(codex)` or the foreground binary; Claude Code hooks add `session_id`, `transcript_path`, `cwd`. |
| Listen smartly | Every changed line is scored. Spinner glyphs and digits are stripped, then character entropy and novelty against recent output decide whether a pane is doing work or looping. No change at all while "processing" = stalled. Permission prompts and `(y/n)` questions = waiting for you. |
| Answer questions | `orc ask "..."` builds a context pack (every pane's state, cwd, last agent message, recent screen) and asks the brain. |
| Send messages | `orc send <pane> "..."` types into a pane, refused when the agent is busy or you were just typing (`--force` overrides). |
| Bug attribution (tla-spec-dev) | On completion in a repo with `specs/` or `test_graph/`, the transcript must contain attribution rows (`kind: CATCH` …, `attribution.yaml`). |
| Self-improvement review | On completion, the transcript must show the review happened (`Skill changes proposed`, `specs/results/deferred/`). |
| Tickets opened | On completion, the transcript must show `gh issue create` or an issue URL. |
| Compaction | Finished panes idle past `compact_after_secs` are reported (or closed, with `auto_compact = true`) after their last message is recorded in the ledger. |
| Docker freezes | `docker info` with a timeout every minute. Three failures: restart Docker Desktop. Two failed restarts: recommend `orc recover mac --yes`. |
| Restart iTerm2 / the Mac and get everything back | A relaunch plan (pane name, provider, cwd, agent session id) is saved to SQLite first; after the restart the daemon (launchd, RunAtLoad) reopens a tab per session with `claude --resume <id>` / `codex resume --last`. |
| Reach you | macOS notification, iMessage, Mail, or an external contact command (your contact plugin), with per-key cooldown. |
| Reminders without polluting an agent's context | `orc remind "..." --in 2h` or `--when pane-idle:<pane>` / `session-complete:<pane>` / `pane-closed:<pane>` / `all-idle` / `docker-up`. |
| Recommendations | `brain.recommend_every_mins` > 0: periodically asks the brain whether there is anything you should do and contacts you only if there is. |

"Completion" is detected from configurable regexes on the screen and on the last assistant
message after a `Stop` hook: `skt ticket close`, `gh pr merge`, `Closes #n`, `rebase-merged`,
`close_tickets.py`, and so on. Judgement happens 20 s later so the agent can finish its own
close-out; a finding is acted on once per pane per six hours.

Intervention mode is `notify` by default: the orchestrator tells you and gives you the
command (`orc nudge <pane> self_improvement`). Set `policy.intervention = "nudge"` and it
types the repair prompt itself, still only into an idle pane you have not touched recently.

## Install

```sh
cargo build --release
./target/release/orc install --apply-hooks --load
```

`install` writes:

- `~/.iterm-orchestrator/hooks/orc-hook.sh`: a relay that reads a hook payload from stdin and
  posts it with `$ITERM_SESSION_ID` to the daemon; it never blocks the agent (1.5 s curl cap).
- `~/Library/LaunchAgents/com.iterm-orchestrator.orc.plist`: RunAtLoad + KeepAlive, so the
  daemon is up from login and survives crashes. Logs: `~/.iterm-orchestrator/logs/`.
- With `--apply-hooks`: merges the relay into `~/.claude/settings.json` for SessionStart,
  UserPromptSubmit, PostToolUse, Notification, Stop and SessionEnd (backup written first,
  existing hooks kept, idempotent).

Codex and Gemini panes are tracked from the screen alone until their hook systems are wired to
the same relay (`orc-hook.sh codex`, `orc-hook.sh gemini`). The endpoint also accepts the
Orca-style form post (`paneKey`, `payload`), so an existing `~/.orca/agent-hooks` relay can be
pointed at it by exporting `ORCA_AGENT_HOOK_PORT`, `ORCA_AGENT_HOOK_TOKEN` and `ORCA_PANE_KEY`.

Config lives at `~/.iterm-orchestrator/config.toml` (created with defaults and a random token
on first run; see `templates/config.example.toml`). `orc config` prints it.

## Use

```sh
orc status                      # every pane: id, provider, state, name, cwd; findings; reminders
orc ask "which pane needs me?"  # brain answers from the live snapshot
orc send 3 "yes"                # pane by 1-based index, id prefix, or name fragment
orc nudge epic self_improvement # type the repair prompt for an invariant
orc remind "merge PR 12" --when pane-idle:epic
orc remind "stand-up" --in 45m
orc reminders / orc forget <id>
orc close <pane>                # compaction by hand
orc recover docker              # restart Docker Desktop and wait for the daemon
orc recover iterm --yes         # quit, reopen, relaunch every agent session
orc recover mac --yes           # save relaunch plan, restart macOS, replay after login
orc events --limit 50           # the ledger
orc notify "subject" "body"     # test the contact channels
```

## Layout

```
src/main.rs        CLI (clap) and daemon assembly
src/config.rs      config.toml schema and defaults (prompts live here, edit them)
src/iterm.rs       Iterm trait + AppleScript adapter; tty -> foreground process / cwd
src/snapshot.rs    pure analysis: provider detection, entropy/novelty, state classification
src/hooks.rs       hook envelope -> AgentEvent; transcript tail readers
src/watcher.rs     pane registry, polling, hook folding, Signal bus, safe_write policy
src/invariants.rs  the rules (self-improvement, tickets, bug attribution, compaction, docker)
src/reminders.rs   timed and conditional reminders
src/brain.rs       headless agent CLI driver + context pack
src/contact.rs     notification / iMessage / Mail / command channels
src/recovery.rs    docker restart, iTerm2 restart with relaunch, macOS restart
src/state.rs       SQLite ledger (events, panes, reminders, invariant log, relaunch plan)
src/server.rs      loopback HTTP API (hooks + CLI)
src/install.rs     hook relay script, launchd plist, settings.json merge
```

Pure logic (classification, invariant decisions, reminder conditions, pane resolution, hook
parsing, settings merge) is unit-tested; `cargo test`.

## Known limits of this first pass

- iTerm2 is driven by AppleScript. It is simple and needs nothing installed, but each poll is
  a few `osascript` round-trips; with dozens of panes raise `watcher.poll_secs`. A websocket
  (Python-API protocol) adapter can replace `AppleScriptIterm` behind the same trait.
- Hooks are wired for Claude Code only. Codex and Gemini get screen-based state and provider
  detection, but no transcript, so the transcript-based invariants do not judge them.
- "Completion" and the invariant markers are substring/regex heuristics over the transcript
  tail (8 MB). Tune them in `config.toml` when a workflow changes its wording.
- The brain has no tools: it answers from the snapshot only, so it cannot inspect files.
