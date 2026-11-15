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
- **The always-on agent** (a Claude Code session in `~/.iterm-orchestrator`, with the
  `iterm-orchestrator` MCP tools) makes the calls, in one session every three hours and one at
  21:00. Every 3 hours it reopens what a restart took, asks you about sessions that went
  inactive, harvests self-improvement findings from sessions you close, judges pending session
  actions, chases dangling PRs and issues (spawning reviewer agents in worktrees), and reviews
  disk usage. At 21:00 it reviews each registered project, keeps pain points and improvement
  candidates per project and across projects in a version-controlled wiki, opens deduplicated
  issues, and sends you a rundown of actionable items and candidates to decide on.
- **You can answer it.** Each run is a Remote Control session: it appears in the Claude app and
  on claude.ai/code ("iterm-orchestrator check Sat 15:00"), so you reply there to continue it.
  The next run stops the previous session. `iterm-orchestrator attach` takes it over in a tab.

You always take precedence: nothing is typed into a pane that is working or that you touched
in the last two minutes, and no session is closed without your decision.

Rust, no tmux, no ACP. iTerm2 through AppleScript; agents report in through their hooks; pane
UUIDs equal the UUID in `ITERM_SESSION_ID`, which is how a hook lands on the right pane. The
variable is inherited, so a hook binds to a pane only when the agent that fired it is the
foreground job on that pane's terminal: a `claude -p` run or a fork started from inside a session
never takes over its tab.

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
self-improvement/    a git repository the agent writes and the daemon commits:
  wiki/              across projects: pain-points, candidates, methodology, plugins/<name>, index
  projects/<owner__name>/  per project: pain-points, candidates, sessions (harvests), README, log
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

### Claude Code and Codex

Claude Code sessions report through the plugin's hooks. Codex sessions are read from what Codex
records itself: its thread index (`~/.codex/state_<n>.sqlite`: every thread with its rollout,
cwd, title, first message, branch, including desktop and IDE threads with no tab) and the rollout
of the thread a tab is showing. A Codex tab is matched to its thread by cwd and by the tab
process's start time against the thread's creation (else recent activity; a binding moves when
the tab runs a new Codex process, or when you `/resume` another thread, never mid-turn); new
rollout lines become turns exactly like Claude's hooks. Codex hooks run in its shared
app-server and carry the tab that started it, so they are routed by thread to the tab showing it
and never move a binding. Any new activity in an inactive or closed session (a prompt, a tool
call, a finished turn, a resumed thread) makes the same record active again. So
both get session ids, stops, completion, transcripts, `reopen` (`codex resume <id>`) and
harvests (`codex exec fork <id> --ephemeral -s read-only`).

While no Codex tab is open the daemon reads no Codex home. With one open it reads only the
homes those tabs use (the home above the tab's cwd, its bound thread's home, `~/.codex`, and
running app-servers' homes, looked up when a tab appears or changes cwd). It stats the thread
index every 10 s and reopens it only after it changed, read-only with the `-shm` mapped read-only
(`readonly_shm`), so an idle drive stays idle.

### Agent PRs

Every ten minutes the daemon scans recent transcripts (Claude and Codex) for PRs an agent created
(`gh pr create` and its output URL), labels them `agent` on GitHub (creating the label), and
records them on the project with the session that opened them. Agents started by `spawn_agent`
are told to label their PRs too.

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

### Schedule, sessions and budget

```toml
[agent]
provider = "claude"
model = "claude-opus-5-5"     # optional; `iterm-orchestrator config set agent.model <id>`
mode = "remote"               # remote: Remote Control session you can continue | headless: claude -p
permission_mode = "auto"      # Claude Code's classifier judges each tool call; all projects in scope
effort = "medium"
max_runs_per_day = 10         # scheduled sessions per day, hard cap
max_budget_usd_per_run = 5.0  # headless runs (--max-budget-usd)

[[schedule]]
name = "check"
every = "3h"
prompt = "periodic_check"
# model = "claude-sonnet-5-5" # per-schedule override

[[schedule]]
name = "daily"
at = "21:00"                  # local; prior-day slots are skipped; no morning catch-up
prompt = "daily_rundown"      # also does the per-project reviews: one session
resets = ["check"]            # the 21:00 session covers that slot's check
```

One agent session per run: at most 8 checks and 1 daily session a day, capped by
`max_runs_per_day`. An idle Remote Control session costs nothing until you continue it. Config
changes (model, effort, prompts) apply from the next run without restarting the daemon. Each run
gets every tracked project, Claude Code's transcripts and Codex's sessions as `--add-dir`;
permission denials are logged (`iterm-orchestrator doctor`). The daemon commits
`self-improvement/` after each run and whenever it has been quiet for two minutes.

## Use

```sh
iterm-orchestrator agenda                  # what the agent has to look at
iterm-orchestrator synopsis                # what is happening across the terminals, from the agent
iterm-orchestrator projects                # projects, sessions by state, review status
iterm-orchestrator project add ~/src/app   # register for the nightly review
iterm-orchestrator decide <session> close  # close_skip | keep
iterm-orchestrator reopen <session>        # or --restarted: everything a restart took
iterm-orchestrator run check|daily         # run a schedule now
iterm-orchestrator attach                  # take the live agent session over in a tab
iterm-orchestrator doctor                  # is everything the agent needs in place?
iterm-orchestrator disk                    # disk usage and the largest agent leftovers
iterm-orchestrator config set agent.model claude-sonnet-5-5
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
`commit_self_improvement`), `disk_report`, `recent_events`.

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
src/codex.rs       Codex thread index, tab-to-thread matching, rollout tailing
src/prs.rs         agent PR detection in transcripts, `agent` label
src/disk.rs        disk facts for cleanup recommendations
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

- Gemini panes get screen-based state only.
- Codex tab-to-thread matching is inferred (cwd, start time, activity); two Codex tabs in the
  same directory started within minutes of each other can be swapped until one of them moves.
- Completion patterns and action markers are heuristics over the transcript tail; the agent
  makes the real call.
- Spawned agents are capped by `policy.max_spawned_per_day` (6); `policy.spawn_agents = false`
  turns them into recommendations.

Scheduled Remote Control runs open a visible iTerm tab. Each new run replaces previous
owned tabs by their saved pane IDs, preserving unrelated tabs with similar titles;
`attach` selects the owned tab even after it is renamed. Restoration resumes the saved conversation. The daemon restores a missing
tab at startup and checks again every minute. Daily rundowns run at 21:00 local time;
a missed night is skipped rather than sent the next morning.

Claude launches prefer the native `~/.local/bin/claude` installation, so an older
Homebrew copy cannot shadow a successful `claude update`.
