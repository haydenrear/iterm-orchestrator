# iterm-orchestrator

The last lever over your coding agents. You run Claude Code and Codex sessions across many
iTerm panes, projects and worktrees; each session sees only itself. `iterm-orchestrator` sees
all of them, across days and restarts, and makes sure nothing they leave behind is forgotten:
the session a reboot took, the PR nobody reviewed, the issue nobody opened, the branch never
pushed, the dependency left dangling, the skill that keeps misleading agents, the flaw in how
we work.

Two halves:

- **The daemon** (Rust, starts at login) keeps the facts. It watches every pane, hears every
  Claude Code hook, keeps a state machine per session, links each session to its project
  (deduped by GitHub repository; worktrees and clones subsumed), indexes every transcript per
  project, computes the agenda, runs the schedule, and enforces the safety rules. It judges
  nothing.
- **The always-on agent** (a Claude Code or Codex session in `~/.iterm-orchestrator`, with
  the `iterm-orchestrator` MCP tools) makes the calls. Every hour it reopens what a restart
  took, asks you about sessions that went inactive, harvests self-improvement findings from
  sessions you close, judges pending session actions, and chases dangling PRs and issues
  (spawning reviewer agents in worktrees). Every night at 21:00 it reviews each registered
  project, opens deduplicated self-improvement issues, compacts a version-controlled
  cross-project wiki, and e-mails you a daily rundown of actionable items.

You always take precedence: nothing is typed into a pane that is working or that you touched
in the last two minutes, and no session is closed without your decision.

Rust, no tmux, no ACP. iTerm2 through AppleScript; agents report in through their hooks; pane
UUIDs equal the UUID in `ITERM_SESSION_ID`, which is how a hook lands on the right pane.

## The three repos

| Repo | What |
|---|---|
| `iterm-orchestrator` (this) | the `iterm-orchestrator` binary: daemon, CLI, MCP server, agent launcher |
| [`iterm-orchestrator-plugin`](https://github.com/haydenrear/iterm-orchestrator-plugin) | skill-manager plugin: builds this repo, wires Claude Code hooks, exposes the MCP tools and `/iterm-orchestrator` |
| [`iterm-orchestrator-contact`](https://github.com/haydenrear/iterm-orchestrator-contact) | skill: reach you by iMessage, Telegram, Gmail SMTP or notification |

## `~/.iterm-orchestrator`

```
config.toml          daemon, watcher, policy, agent, contact, [[schedule]] entries
CLAUDE.md / AGENTS.md  the agent's standing instructions (edit freely)
prompts/<name>.md    hourly_check, daily_rundown, project_review, closure, synopsis, and what
                     is typed into or asked of sessions (self_improvement, self_improvement_query, ...)
actions/<name>.toml  session actions: the plugin system (trigger, prompt, mode)
sessions/<id>.json   one record per agent session: state, project, worktree, closure, harvest
projects/<key>.json  one record per project: roots, worktrees, registration, reviews, issues, spawns
self-improvement/    a git repository the agent writes and the daemon commits after every run:
  wiki/              cross-project: index, patterns, methodology, plugins/<name>
  projects/<key>/    per project: README, findings (compacted), sessions (harvests), log
  daily/<date>.md    the daily rundown (kept 30 days)
memory.md            short operational memory between runs
restarts.jsonl       every docker / iTerm2 / mac restart and reopen
iterm-orchestrator.sqlite   the event ledger and schedule clock
```

### Sessions

```
discovered -> active <-> stopped -> completed
any live state -> inactive    pane closed, agent exited, or missing after a restart
inactive -> active            reopened (by you or the agent)
inactive -> closed            only by your closure decision
closed -> active              the same session resumed later
```

A session that loses its pane is never forgotten and never closed for you: it becomes
`inactive`, lands on the agenda, and the agent either reopens it (when a restart or crash took
it) or asks you: closing it? harvest its self-improvement findings first? Answer with
`iterm-orchestrator decide <session> close|close_skip|keep`, or tell the agent.

A harvest asks the session itself, in a fork (`claude -p --resume <id> --fork-session`), so it
answers with its full context and the original conversation is untouched. Each session is
harvested once; findings are deduped per project and across projects in the wiki.

### Projects

Each session's cwd is resolved with git: the main worktree and the `origin` remote. Projects are
keyed by GitHub repository id (via `gh`), else by `github.com/owner/name`, else by path, and
matched on id, slug or root, so a linked worktree, a second clone, or a renamed repository all
fold into one project. `project_transcripts` finds every Claude Code and Codex transcript that
ran in a project's directories, including sessions the daemon never saw.

Projects are tracked automatically; `iterm-orchestrator project add <path>` registers one for
the nightly review.

### Actions: the plugin system

Each `actions/<name>.toml` is a session action the daemon tracks on every session:

```toml
name = "tickets_opened"
description = "Work finished. Check that follow-up issues and the PR exist; nothing dangling."
on = "work_completed"     # work_completed | stop | pane_idle | session_inactive | pane_closed
satisfied_by = ["gh issue create"]   # transcript markers: a hint; absent -> the agent decides
only_in_repo_with = []    # e.g. ["specs/"] for tla-spec-dev repos
prompt = "tickets_opened" # prompts/tickets_opened.md
mode = "agent"            # agent (queue on the agenda) | agent_now | nudge | notify
delay_secs = 20
```

Built-ins: `closure` (on `session_inactive`), `self_improvement`, `tickets_opened`,
`bug_attribution` (repos with `specs/`). The agent adds its own with `register_action`; from then
on the daemon records it on every session when its trigger fires.

### Schedule

```toml
[[schedule]]
name = "hourly"
every = "1h"
prompt = "hourly_check"

[[schedule]]
name = "daily"
at = "21:00"                       # local; a slot missed while the Mac slept runs on wake
prompt = "daily_rundown"
per_project_prompt = "project_review"   # one fresh agent per registered project first
```

Scheduled runs start fresh (`claude -p`, tools: the MCP tools plus Read/Glob/Grep/Edit/Write,
edits confined to `~/.iterm-orchestrator`); their memory is the files. Runs are serialized; the
last start of each is kept in the ledger, so a restart neither repeats nor skips one. After each
run the daemon commits `self-improvement/` (and pushes, with `self_improvement.remote`).

## Use

```sh
iterm-orchestrator agenda                  # what the agent has to look at
iterm-orchestrator synopsis                # what is happening across the terminals, from the agent
iterm-orchestrator projects                # projects, sessions by state, review status
iterm-orchestrator project add ~/src/app   # register for the nightly review
iterm-orchestrator decide <session> close  # close_skip | keep
iterm-orchestrator reopen <session>        # or --restarted: everything a restart took
iterm-orchestrator run hourly|daily        # run a schedule now
iterm-orchestrator agent                   # talk to the always-on agent (persistent session)
iterm-orchestrator status | sessions | session <id> | events
iterm-orchestrator send <pane> "yes" | nudge <pane> <prompt> | remind "..." --in 45m
iterm-orchestrator recover docker | iterm --yes | mac --yes
```

MCP tools (`iterm-orchestrator mcp`): terminals (`list_panes`, `read_screen`), sessions
(`list_sessions`, `get_session`, `read_transcript`, `agenda`), projects (`list_projects`,
`get_project`, `register_project`, `project_transcripts`, `search_project`), GitHub
(`list_prs`, `get_pr`, `list_issues`, `open_issue`), acting (`reopen_session`,
`decide_session`, `query_session`, `record_harvest`, `spawn_agent`, `nudge`, `send_to_pane`,
`set_session_action`, `notify`, `send_report`, `remind`, `close_pane`, `recover`), extending
(`register_action`, `list_actions`, `read_prompt`), memory (`read_memory`, `write_memory`,
`commit_self_improvement`), `recent_events`.

## Install

```sh
skill-manager install github:haydenrear/iterm-orchestrator-plugin   # builds the binary, installs the contact skill, wires hooks
iterm-orchestrator install --load                                   # launchd: daemon from login, KeepAlive
iterm-orchestrator project add <repo>                               # for each project you want reviewed nightly
iterm-orchestrator-contact --setup                                  # then the Gmail app password in the keychain for the rundown
```

Contact: `[contact] channels = ["command"]`, `command = ["iterm-orchestrator-contact"]`;
`report_channels = ["mail", "notification"]` for the daily rundown (`mail` goes through the
contact command as `--channel mail`).

## Testing

| Layer | What | Run |
|---|---|---|
| Unit | state machine, projects and dedupe, transcript index, agenda, schedule clock, action judgement, MCP protocol | `cargo test` |
| Behaviour | `itermOrchestratorContainer`: daemon in Docker with a fake iTerm and a stand-in agent that drives the real MCP tools; projects, closure, harvest, spawn, schedules, reopen after restart | `<test-graph skill>/scripts/run.py itermOrchestratorContainer` |
| Model | `specs/program_model/Internal.tla` (UserPrecedence, ClosedOnlyByDecision, HarvestAtMostOnce, PaneGoneMeansNotLive, ...) and `Attention.tla` (WaitingIsAnnounced) | `run_tlc.sh specs/program_model/<M>.tla specs/program_model/<M>.cfg` |

Defects found so far, and what each test cannot see, are in `specs/results/attribution.yaml`.

## Layout

```
src/main.rs        CLI, daemon assembly, hook relay, ensure
src/config.rs      ~/.iterm-orchestrator layout, config.toml, schedules, prompts, actions
src/session.rs     session state machine, closure decisions, harvests
src/project.rs     git/worktree resolution, project dedupe, transcript index and search, worktrees for spawned agents
src/agenda.rs      the deterministic agenda
src/schedule.rs    the hourly/daily clock and nightly per-project fan-out
src/selfimprove.rs the self-improvement git repository
src/github.rs      gh: PRs, issues, deduplicated issue creation
src/invariants.rs  action engine (plugin system), done notifications, attention, compaction, docker health
src/agent.rs       agent launcher (claude / codex / command), session queries in a fork
src/mcp.rs         stdio MCP server over the daemon API
src/watcher.rs     pane registry, polling, hooks, project linking, deactivation, safe_write
src/server.rs      loopback HTTP API
src/iterm.rs       Iterm trait, AppleScript adapter, fake backend
src/snapshot.rs src/hooks.rs src/reminders.rs src/brain.rs src/contact.rs src/recovery.rs src/state.rs src/install.rs
```

## Known limits

- Codex and Gemini panes get screen-based state only (no hooks); `query_session` forks Claude
  Code sessions only.
- Completion patterns and action markers are heuristics over the transcript tail; the agent
  makes the real call.
- Spawned agents are capped by `policy.max_spawned_per_day` (6); `policy.spawn_agents = false`
  turns them into recommendations.
