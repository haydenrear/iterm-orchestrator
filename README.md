# iterm-orchestrator (`iterm-orchestrator`)

One daemon that watches every iTerm2 pane on this Mac, knows which agent is in it (Claude
Code, Codex, Gemini, or a plain shell), keeps a state machine per agent session in `~/.iterm-orchestrator`,
enforces the end-of-session actions agents forget, and recovers the machine when Docker or
iTerm2 wedge. The orchestrator itself is an agent: a Claude Code (or Codex) session run from
`~/.iterm-orchestrator` with the `iterm-orchestrator` MCP tools, on demand (`iterm-orchestrator agent`) and on a schedule.

The user always takes precedence: `iterm-orchestrator` never types into a pane that is busy or that you
touched in the last two minutes.

Rust, no tmux, no ACP. iTerm2 is driven through its AppleScript dictionary (`osascript`);
agents report in through their own hook systems; pane UUIDs from AppleScript equal the UUID in
`ITERM_SESSION_ID`, which is how a hook event lands on the right pane.

## The three repos

| Repo | What |
|---|---|
| `iterm-orchestrator` (this) | the `iterm-orchestrator` binary: daemon, CLI, MCP server, agent launcher |
| [`iterm-orchestrator-plugin`](https://github.com/haydenrear/iterm-orchestrator-plugin) | skill-manager plugin: clones and builds this repo into `iterm-orchestrator`, wires Claude Code hooks (SessionStart runs `iterm-orchestrator ensure`, every event relays with `iterm-orchestrator hook claude`), exposes the `iterm-orchestrator` MCP server and `/iterm-orchestrator` command |
| [`iterm-orchestrator-contact`](https://github.com/haydenrear/iterm-orchestrator-contact) | skill: `iterm-orchestrator-contact` CLI reaching you by iMessage, Telegram, Gmail SMTP or notification |

## `~/.iterm-orchestrator`

```
config.toml          daemon, watcher, policy, agent, contact, docker settings
CLAUDE.md / AGENTS.md  the orchestrator agent's standing instructions (edit freely)
prompts/<name>.md    what a nudge types into a pane, or what the agent is asked (scheduled_review)
actions/<name>.toml  the state-machine actions: trigger, satisfying transcript markers, mode
sessions/<id>.json   one record per agent session: state, stops, prompts, actions, restarts, history
memory.md            the orchestrator agent's notes between runs
restarts.jsonl       every docker / iTerm2 / mac restart iterm-orchestrator performed
iterm-orchestrator.sqlite           the event ledger (hooks, state changes, nudges, contacts)
agent/               persistent agent session id, generated mcp.json
logs/
```

### Session state machine

```
discovered -> active -> stopped -> completed -> reviewing -> reviewed -> closed
                ^          |           |            |            |
                +----------+-----------+------------+------------+   (user keeps going)
```

- `active`: a user prompt or tool event arrived, or the pane is visibly working.
- `stopped`: a `Stop` hook; every stop is appended to `stops`, the last assistant message kept.
- `completed`: a completion pattern (`skt ticket close`, `gh pr merge`, `Closes #n`, ...)
  fired in the last message or on screen.
- `reviewing` / `reviewed`: an action was nudged, notified or handed to the agent; all actions
  settled.
- `closed`: the pane went away or was compacted. A relaunch re-opens it as `active`.

A record is keyed `pane:<id>` until a hook reveals the agent's own session id, then re-keyed.

### Actions

Each `actions/<name>.toml`:

```toml
name = "self_improvement"
on = "work_completed"          # work_completed | stop | pane_idle | pane_closed
satisfied_by = ["Skill changes proposed", "specs/results/deferred/"]   # transcript markers
only_in_repo_with = []         # e.g. ["specs/"] for tla-spec-dev repos
prompt = "self_improvement"    # prompts/self_improvement.md
mode = "notify"                # notify | nudge | agent
delay_secs = 20                # let the agent finish its own close-out first
once_per_session = true
enabled = true
```

Built-ins written on first run: `self_improvement`, `tickets_opened`, `bug_attribution`
(only in repos with `specs/`). Add a file to add an action; the daemon reloads them on every
trigger. Outcomes land on the session record (`actions.<name>.status`: pending, satisfied,
nudged, notified, agent, done, skipped) and in the ledger.

## The orchestrator agent

```sh
iterm-orchestrator agent                                  # interactive Claude Code session over ~/.iterm-orchestrator
iterm-orchestrator agent --once --task "which pane needs me?"   # headless, prints the answer
iterm-orchestrator agent --fresh                          # drop the persistent session
```

`agent.provider` is `claude` (default) or `codex`. The session id is persisted in
`~/.iterm-orchestrator/agent/` so the agent remembers earlier runs; `memory.md` is its durable memory. The
daemon runs `iterm-orchestrator agent --once` every `agent.every_mins` (default 30) with
`prompts/scheduled_review.md`; actions with `mode = "agent"` hand their decision to it.

MCP tools (`iterm-orchestrator mcp`, stdio): `list_panes`, `read_screen`, `list_sessions`, `get_session`,
`read_transcript`, `set_session_action`, `send_to_pane`, `nudge`, `notify`, `remind`,
`close_pane`, `recover`, `recent_events`, `read_memory`, `write_memory`, `read_prompt`,
`list_actions`. The plugin's `.mcp.json` makes them available in every Claude Code session.

## Install

Through the plugin (preferred):

```sh
skill-manager install github:haydenrear/iterm-orchestrator-plugin   # builds iterm-orchestrator, installs iterm-orchestrator-contact, wires hooks
iterm-orchestrator install --load                                   # launchd agent: daemon from login, KeepAlive
```

By hand:

```sh
cargo build --release && ./target/release/iterm-orchestrator init
./target/release/iterm-orchestrator install --apply-hooks --load    # hooks call `iterm-orchestrator hook claude`
```

## Use

```sh
iterm-orchestrator status                       # panes: id, provider, state, name, cwd; findings; reminders
iterm-orchestrator sessions [--state completed] # the state machine records
iterm-orchestrator session <id-prefix>
iterm-orchestrator ask "which pane needs me?"   # quick answer from the snapshot (no tools)
iterm-orchestrator send 3 "yes"                 # by index, id prefix, or name fragment
iterm-orchestrator nudge epic self_improvement  # type prompts/self_improvement.md into an idle pane
iterm-orchestrator remind "merge PR 12" --when pane-idle:epic   # or --in 45m; conditions: session-complete:, pane-closed:, all-idle, docker-up
iterm-orchestrator close <pane>                 # compaction by hand
iterm-orchestrator recover docker | iterm --yes | mac --yes
iterm-orchestrator events --limit 50
iterm-orchestrator notify "subject" "body"      # test the contact channels
iterm-orchestrator ensure                       # start the daemon if it is down (SessionStart hook does this)
```

Contact: `[contact] channels = ["command"]`, `command = ["iterm-orchestrator-contact"]` routes through the
iterm-orchestrator-contact skill (iMessage first, Telegram, Gmail, notification). The built-in channels
`notification`, `imessage`, `mail` still work without it.

## Testing

| Layer | What | Run |
|---|---|---|
| Unit | classification, state machine, action judgement, MCP protocol, fake backend | `cargo test` |
| Behaviour | `itermOrchestratorContainer` test graph: daemon in Docker with the fake iTerm backend; hooks in, session records, actions, user precedence, attention, MCP, pane closure out | `<test-graph skill>/scripts/run.py itermOrchestratorContainer` |
| Model | `specs/program_model/Internal.tla`: UserPrecedence, WaitingIsAnnounced, SatisfiedMeansMarker, ClosedMeansPaneGone | `run_tlc.sh specs/program_model/Internal.tla specs/program_model/Internal.cfg` |

`ITERM_ORCHESTRATOR_ITERM=fake ITERM_ORCHESTRATOR_FAKE_ITERM_DIR=<dir>` swaps iTerm2 for a directory: `sessions.json` scripts the
panes, `writes.jsonl` records everything iterm-orchestrator typed. Defects found so far, and what each test cannot
see, are in `specs/results/attribution.yaml`.

## Layout

```
src/main.rs        CLI (clap), daemon assembly, hook relay, ensure
src/config.rs      ~/.iterm-orchestrator layout, config.toml, prompts, actions
src/session.rs     session state machine + JSON persistence
src/invariants.rs  action engine, compaction, docker health
src/agent.rs       orchestrator agent launcher (claude / codex), scheduler
src/mcp.rs         stdio MCP server over the daemon API
src/iterm.rs       Iterm trait + AppleScript adapter; tty -> foreground process / cwd
src/snapshot.rs    provider detection, entropy/novelty, pane state classification
src/hooks.rs       hook envelope -> AgentEvent; transcript readers
src/watcher.rs     pane registry, polling, hook folding, Signal bus, safe_write policy
src/reminders.rs   timed and conditional reminders
src/brain.rs       headless CLI driver for `iterm-orchestrator ask`
src/contact.rs     notification / iMessage / Mail / command channels
src/recovery.rs    docker restart, iTerm2 restart with relaunch, macOS restart, restarts.jsonl
src/state.rs       SQLite ledger
src/server.rs      loopback HTTP API (hooks, CLI, MCP)
src/install.rs     launchd plist, settings.json merge
```

`cargo test` covers the pure parts: classification, state machine, action judgement,
reminder conditions, pane resolution, hook parsing, MCP protocol, settings merge.

## Known limits

- Codex and Gemini panes get screen-based state only; without a hook relay there is no
  transcript, so transcript-based actions do not judge them. Wire their hooks to
  `iterm-orchestrator hook codex` / `iterm-orchestrator hook gemini` when available.
- Completion and action markers are substring/regex heuristics over the transcript tail.
- AppleScript polling costs a few `osascript` calls per pane per poll; raise
  `watcher.poll_secs` with many panes. A websocket adapter can replace `AppleScriptIterm`.
