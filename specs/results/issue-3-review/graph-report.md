# Validation report — 20261025-151034

**Graph**: `itermOrchestratorContainer`

**Trace ID**: `18c7a15602079f50adfcf2565bdb12b1`

**Overall**: PASSED

**Execution scope**: full graph

**Plan evidence**: 18/18 expected node envelopes observed

**Input-context evidence**: 18/18 expected node snapshots observed

**Nodes**: 18 (passed=18, failed=0, errored=0)

| Node | Status | Duration | Input context | Captured stdout |
|---|---|---|---|---|
| `iterm-orchestrator.actions.on-completion` | **PASS** | 527ms | [context/iterm-orchestrator.actions.on-completion.input.json](context/iterm-orchestrator.actions.on-completion.input.json) | [node-logs/iterm-orchestrator.actions.on-completion.stdout.log](node-logs/iterm-orchestrator.actions.on-completion.stdout.log) |
| `iterm-orchestrator.agents.spawned` | **PASS** | 1089ms | [context/iterm-orchestrator.agents.spawned.input.json](context/iterm-orchestrator.agents.spawned.input.json) | [node-logs/iterm-orchestrator.agents.spawned.stdout.log](node-logs/iterm-orchestrator.agents.spawned.stdout.log) |
| `iterm-orchestrator.attention.waiting` | **PASS** | 334ms | [context/iterm-orchestrator.attention.waiting.input.json](context/iterm-orchestrator.attention.waiting.input.json) | [node-logs/iterm-orchestrator.attention.waiting.stdout.log](node-logs/iterm-orchestrator.attention.waiting.stdout.log) |
| `iterm-orchestrator.codex.tracked` | **PASS** | 3614ms | [context/iterm-orchestrator.codex.tracked.input.json](context/iterm-orchestrator.codex.tracked.input.json) | [node-logs/iterm-orchestrator.codex.tracked.stdout.log](node-logs/iterm-orchestrator.codex.tracked.stdout.log) |
| `iterm-orchestrator.daemon.running` | **PASS** | 807ms | [context/iterm-orchestrator.daemon.running.input.json](context/iterm-orchestrator.daemon.running.input.json) | [node-logs/iterm-orchestrator.daemon.running.stdout.log](node-logs/iterm-orchestrator.daemon.running.stdout.log) |
| `iterm-orchestrator.evidence` | **PASS** | 1206ms | [context/iterm-orchestrator.evidence.input.json](context/iterm-orchestrator.evidence.input.json) | [node-logs/iterm-orchestrator.evidence.stdout.log](node-logs/iterm-orchestrator.evidence.stdout.log) |
| `iterm-orchestrator.image.built` | **PASS** | 12949ms | [context/iterm-orchestrator.image.built.input.json](context/iterm-orchestrator.image.built.input.json) | [node-logs/iterm-orchestrator.image.built.stdout.log](node-logs/iterm-orchestrator.image.built.stdout.log) |
| `iterm-orchestrator.mcp.contract` | **PASS** | 342ms | [context/iterm-orchestrator.mcp.contract.input.json](context/iterm-orchestrator.mcp.contract.input.json) | [node-logs/iterm-orchestrator.mcp.contract.stdout.log](node-logs/iterm-orchestrator.mcp.contract.stdout.log) |
| `iterm-orchestrator.projects.deduped` | **PASS** | 478ms | [context/iterm-orchestrator.projects.deduped.input.json](context/iterm-orchestrator.projects.deduped.input.json) | [node-logs/iterm-orchestrator.projects.deduped.stdout.log](node-logs/iterm-orchestrator.projects.deduped.stdout.log) |
| `iterm-orchestrator.remote.lifecycle` | **PASS** | 1635ms | [context/iterm-orchestrator.remote.lifecycle.input.json](context/iterm-orchestrator.remote.lifecycle.input.json) | [node-logs/iterm-orchestrator.remote.lifecycle.stdout.log](node-logs/iterm-orchestrator.remote.lifecycle.stdout.log) |
| `iterm-orchestrator.schedule.runs` | **PASS** | 891ms | [context/iterm-orchestrator.schedule.runs.input.json](context/iterm-orchestrator.schedule.runs.input.json) | [node-logs/iterm-orchestrator.schedule.runs.stdout.log](node-logs/iterm-orchestrator.schedule.runs.stdout.log) |
| `iterm-orchestrator.session.closure` | **PASS** | 1230ms | [context/iterm-orchestrator.session.closure.input.json](context/iterm-orchestrator.session.closure.input.json) | [node-logs/iterm-orchestrator.session.closure.stdout.log](node-logs/iterm-orchestrator.session.closure.stdout.log) |
| `iterm-orchestrator.session.lifecycle` | **PASS** | 1047ms | [context/iterm-orchestrator.session.lifecycle.input.json](context/iterm-orchestrator.session.lifecycle.input.json) | [node-logs/iterm-orchestrator.session.lifecycle.stdout.log](node-logs/iterm-orchestrator.session.lifecycle.stdout.log) |
| `iterm-orchestrator.session.reopen-after-restart` | **PASS** | 6476ms | [context/iterm-orchestrator.session.reopen-after-restart.input.json](context/iterm-orchestrator.session.reopen-after-restart.input.json) | [node-logs/iterm-orchestrator.session.reopen-after-restart.stdout.log](node-logs/iterm-orchestrator.session.reopen-after-restart.stdout.log) |
| `iterm-orchestrator.session.state-machine` | **PASS** | 343ms | [context/iterm-orchestrator.session.state-machine.input.json](context/iterm-orchestrator.session.state-machine.input.json) | [node-logs/iterm-orchestrator.session.state-machine.stdout.log](node-logs/iterm-orchestrator.session.state-machine.stdout.log) |
| `iterm-orchestrator.sessions.stay-bound` | **PASS** | 13306ms | [context/iterm-orchestrator.sessions.stay-bound.input.json](context/iterm-orchestrator.sessions.stay-bound.input.json) | [node-logs/iterm-orchestrator.sessions.stay-bound.stdout.log](node-logs/iterm-orchestrator.sessions.stay-bound.stdout.log) |
| `iterm-orchestrator.user.precedence` | **PASS** | 4398ms | [context/iterm-orchestrator.user.precedence.input.json](context/iterm-orchestrator.user.precedence.input.json) | [node-logs/iterm-orchestrator.user.precedence.stdout.log](node-logs/iterm-orchestrator.user.precedence.stdout.log) |
| `iterm-orchestrator.workspace.seeded` | **PASS** | 2423ms | [context/iterm-orchestrator.workspace.seeded.input.json](context/iterm-orchestrator.workspace.seeded.input.json) | [node-logs/iterm-orchestrator.workspace.seeded.stdout.log](node-logs/iterm-orchestrator.workspace.seeded.stdout.log) |

## `iterm-orchestrator.actions.on-completion` — **PASS**

executor start: `2026-10-25T15:10:52.107594Z`

executor end: `2026-10-25T15:10:52.634371Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.actions.on-completion.input.json](context/iterm-orchestrator.actions.on-completion.input.json)

### Assertions

| Name | Status |
|---|---|
| ticket_actions_pending_for_agent | **PASS** |
| ticket_actions_on_agenda | **PASS** |
| ticket_state_completed | **PASS** |
| done_actions_satisfied | **PASS** |
| done_no_bug_attribution_outside_tla_repo | **PASS** |
| daemon_typed_no_close_out | **PASS** |
| user_told_ticket_done | **PASS** |
| user_told_docs_done | **PASS** |

### Metrics

- `durationMs`: 283

**Node-process stdout**: [node-logs/iterm-orchestrator.actions.on-completion.stdout.log](node-logs/iterm-orchestrator.actions.on-completion.stdout.log)

---

## `iterm-orchestrator.agents.spawned` — **PASS**

executor start: `2026-10-25T15:10:59.527838Z`

executor end: `2026-10-25T15:11:00.616438Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.agents.spawned.input.json](context/iterm-orchestrator.agents.spawned.input.json)

### Assertions

| Name | Status |
|---|---|
| worktree_next_to_root | **PASS** |
| branch_created | **PASS** |
| tab_runs_agent_with_task | **PASS** |
| tab_in_worktree | **PASS** |
| spawn_recorded_on_project | **PASS** |
| spawned_session_in_project | **PASS** |

### Metrics

- `durationMs`: 855

**Node-process stdout**: [node-logs/iterm-orchestrator.agents.spawned.stdout.log](node-logs/iterm-orchestrator.agents.spawned.stdout.log)

---

## `iterm-orchestrator.attention.waiting` — **PASS**

executor start: `2026-10-25T15:10:57.066201Z`

executor end: `2026-10-25T15:10:57.400550Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.attention.waiting.input.json](context/iterm-orchestrator.attention.waiting.input.json)

### Assertions

| Name | Status |
|---|---|
| classified_waiting | **PASS** |
| user_contacted | **PASS** |

### Metrics

- `durationMs`: 91

**Node-process stdout**: [node-logs/iterm-orchestrator.attention.waiting.stdout.log](node-logs/iterm-orchestrator.attention.waiting.stdout.log)

---

## `iterm-orchestrator.codex.tracked` — **PASS**

executor start: `2026-10-25T15:11:00.631199Z`

executor end: `2026-10-25T15:11:04.245456Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.codex.tracked.input.json](context/iterm-orchestrator.codex.tracked.input.json)

### Assertions

| Name | Status |
|---|---|
| bound_to_the_thread_it_started | **PASS** |
| transcript_is_the_rollout | **PASS** |
| linked_to_project | **PASS** |
| turn_became_prompt_and_stop | **PASS** |
| completion_detected_from_rollout | **PASS** |
| transcript_readable | **PASS** |
| reopen_resumes_the_thread | **PASS** |

### Metrics

- `durationMs`: 3374

**Node-process stdout**: [node-logs/iterm-orchestrator.codex.tracked.stdout.log](node-logs/iterm-orchestrator.codex.tracked.stdout.log)

---

## `iterm-orchestrator.daemon.running` — **PASS**

executor start: `2026-10-25T15:10:47.390850Z`

executor end: `2026-10-25T15:10:48.197667Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.daemon.running.input.json](context/iterm-orchestrator.daemon.running.input.json)

### Assertions

| Name | Status |
|---|---|
| status_answers | **PASS** |
| home_has_actions | **PASS** |
| home_has_prompts | **PASS** |
| home_has_closure_action | **PASS** |
| self_improvement_is_a_git_repo | **PASS** |
| home_has_agent_instructions | **PASS** |

### Metrics

- `durationMs`: 568

### Published context

- `container`: `iterm-orchestrator-tg`
- `baseUrl`: `http://127.0.0.1:59794`

**Node-process stdout**: [node-logs/iterm-orchestrator.daemon.running.stdout.log](node-logs/iterm-orchestrator.daemon.running.stdout.log)

---

## `iterm-orchestrator.evidence` — **PASS**

executor start: `2026-10-25T15:11:26.664077Z`

executor end: `2026-10-25T15:11:27.870303Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.evidence.input.json](context/iterm-orchestrator.evidence.input.json)

### Assertions

| Name | Status |
|---|---|
| container_removed | **PASS** |

### Metrics

- `durationMs`: 464

### Artifacts

- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/contacts.log`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/contacts.log)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/daemon.log`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/daemon.log)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/events.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/events.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/projects/github.com_acme_tla-repo.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/projects/github.com_acme_tla-repo.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/projects/github.com_acme_widget.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/projects/github.com_acme_widget.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/.gitignore`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/.gitignore)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/README.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/README.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/daily/2026-10-25.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/daily/2026-10-25.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/README.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/README.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/candidates.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/candidates.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/log.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/log.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/pain-points.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/pain-points.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/sessions.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/projects/acme__widget/sessions.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/check.agenda.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/check.agenda.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/check.txt`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/check.txt)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/daily.agenda.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/daily.agenda.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/daily.report.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/daily.report.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/daily.txt`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/daily.txt)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/project_review_github.com_acme_widget.agenda.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/project_review_github.com_acme_widget.agenda.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/project_review_github.com_acme_widget.dir`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/project_review_github.com_acme_widget.dir)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/project_review_github.com_acme_widget.txt`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/runs/project_review_github.com_acme_widget.txt)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/wiki/candidates.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/wiki/candidates.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/wiki/index.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/wiki/index.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/wiki/pain-points.md`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement/wiki/pain-points.md)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement.log`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/self-improvement.log)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/01a16ff1-0000-7000-8000-00000000c0de.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/01a16ff1-0000-7000-8000-00000000c0de.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/01a1cafe-0000-7000-8000-00000000c0de.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/01a1cafe-0000-7000-8000-00000000c0de.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/old-thread.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/old-thread.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_FAKE-0001.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_FAKE-0001.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_FAKE-0003.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_FAKE-0003.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-PARENT.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-PARENT.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-TICKET.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-TICKET.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-WAIT.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-WAIT.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-WT.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/pane_P-WT.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-done-0002.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-done-0002.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-idle-0003.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-idle-0003.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-parent-71c7d564.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-parent-71c7d564.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-ticket-0001.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-ticket-0001.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-wt-0004.json`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/sessions/sess-wt-0004.json)
- `iterm-orchestrator` — [`/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/writes.jsonl`](/Users/hayde/IdeaProjects/iterm-orchestrator-3-review/test_graph/build/validation-reports/20261025-151034/iterm-orchestrator-evidence/writes.jsonl)

**Node-process stdout**: [node-logs/iterm-orchestrator.evidence.stdout.log](node-logs/iterm-orchestrator.evidence.stdout.log)

---

## `iterm-orchestrator.image.built` — **PASS**

executor start: `2026-10-25T15:10:34.412938Z`

executor end: `2026-10-25T15:10:47.361140Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.image.built.input.json](context/iterm-orchestrator.image.built.input.json)

### Assertions

| Name | Status |
|---|---|
| image_built | **PASS** |

### Metrics

- `durationMs`: 12719

### Published context

- `image`: `iterm-orchestrator-test:tg`
- `digest`: `sha256:f0616455f30042d2e54409ff669f3c7d18c05d5e5c596a92df25671b711d3aaf`

**Node-process stdout**: [node-logs/iterm-orchestrator.image.built.stdout.log](node-logs/iterm-orchestrator.image.built.stdout.log)

---

## `iterm-orchestrator.mcp.contract` — **PASS**

executor start: `2026-10-25T15:10:57.418280Z`

executor end: `2026-10-25T15:10:57.760807Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.mcp.contract.input.json](context/iterm-orchestrator.mcp.contract.input.json)

### Assertions

| Name | Status |
|---|---|
| initialize_names_server | **PASS** |
| no_reply_to_notification | **PASS** |
| core_tools_listed | **PASS** |
| orchestrator_tools_listed | **PASS** |
| register_action_writes_files | **PASS** |
| registered_action_listed | **PASS** |
| agenda_tool_answers | **PASS** |
| disk_report_answers | **PASS** |
| get_session_reads_daemon | **PASS** |
| read_transcript_returns_last_turn | **PASS** |
| unknown_tool_is_error | **PASS** |

### Metrics

- `durationMs`: 102

**Node-process stdout**: [node-logs/iterm-orchestrator.mcp.contract.stdout.log](node-logs/iterm-orchestrator.mcp.contract.stdout.log)

---

## `iterm-orchestrator.projects.deduped` — **PASS**

executor start: `2026-10-25T15:10:57.777952Z`

executor end: `2026-10-25T15:10:58.255990Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.projects.deduped.input.json](context/iterm-orchestrator.projects.deduped.input.json)

### Assertions

| Name | Status |
|---|---|
| worktree_session_in_widget | **PASS** |
| worktree_and_branch_recorded | **PASS** |
| root_session_in_widget | **PASS** |
| exactly_two_projects | **PASS** |
| clone_registered_the_same_project | **PASS** |
| both_clones_are_roots | **PASS** |
| worktree_subsumed | **PASS** |
| unseen_session_transcript_found | **PASS** |
| worktree_transcript_found | **PASS** |
| sibling_slug_excluded | **PASS** |
| search_finds_unseen_session | **PASS** |

### Metrics

- `durationMs`: 246

### Published context

- `widget`: `github.com/acme/widget`

**Node-process stdout**: [node-logs/iterm-orchestrator.projects.deduped.stdout.log](node-logs/iterm-orchestrator.projects.deduped.stdout.log)

---

## `iterm-orchestrator.remote.lifecycle` — **PASS**

executor start: `2026-10-25T15:11:18.502157Z`

executor end: `2026-10-25T15:11:20.137094Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.remote.lifecycle.input.json](context/iterm-orchestrator.remote.lifecycle.input.json)

### Assertions

| Name | Status |
|---|---|
| startup_restores_one_tab | **PASS** |
| command_enables_remote_control | **PASS** |
| attach_uses_owned_id_after_rename | **PASS** |
| renamed_previous_tab_closed | **PASS** |
| similar_title_user_tab_preserved | **PASS** |
| closed_tab_is_not_live | **PASS** |
| concurrent_attach_creates_one_tab | **PASS** |
| restoration_resumes_conversation | **PASS** |
| missing_transcript_starts_fresh | **PASS** |

### Metrics

- `durationMs`: 1400

**Node-process stdout**: [node-logs/iterm-orchestrator.remote.lifecycle.stdout.log](node-logs/iterm-orchestrator.remote.lifecycle.stdout.log)

---

## `iterm-orchestrator.schedule.runs` — **PASS**

executor start: `2026-10-25T15:11:17.591422Z`

executor end: `2026-10-25T15:11:18.482717Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.schedule.runs.input.json](context/iterm-orchestrator.schedule.runs.input.json)

### Assertions

| Name | Status |
|---|---|
| check_ran_at_start | **PASS** |
| check_agent_used_mcp_agenda | **PASS** |
| registered_project_reviewed | **PASS** |
| unregistered_project_not_reviewed | **PASS** |
| review_wrote_project_notes | **PASS** |
| last_review_marked | **PASS** |
| rundown_written | **PASS** |
| report_sent_by_mail_channel | **PASS** |
| committed_review_and_rundown | **PASS** |

### Metrics

- `durationMs`: 664

### Published context

- `today`: `2026-10-25`

**Node-process stdout**: [node-logs/iterm-orchestrator.schedule.runs.stdout.log](node-logs/iterm-orchestrator.schedule.runs.stdout.log)

---

## `iterm-orchestrator.session.closure` — **PASS**

executor start: `2026-10-25T15:10:58.276889Z`

executor end: `2026-10-25T15:10:59.506500Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.session.closure.input.json](context/iterm-orchestrator.session.closure.input.json)

### Assertions

| Name | Status |
|---|---|
| pane_gone_means_inactive_not_closed | **PASS** |
| closure_action_pending_for_agent | **PASS** |
| registered_action_tracked_automatically | **PASS** |
| agenda_asks_about_inactive_session | **PASS** |
| decision_closes | **PASS** |
| project_harvest_pending | **PASS** |
| agenda_lists_harvest | **PASS** |
| query_reaches_session | **PASS** |
| harvest_recorded | **PASS** |
| second_harvest_refused | **PASS** |
| project_harvest_moved_to_harvested | **PASS** |
| agenda_clear_of_harvest | **PASS** |

### Metrics

- `durationMs`: 988

**Node-process stdout**: [node-logs/iterm-orchestrator.session.closure.stdout.log](node-logs/iterm-orchestrator.session.closure.stdout.log)

---

## `iterm-orchestrator.session.lifecycle` — **PASS**

executor start: `2026-10-25T15:10:50.674188Z`

executor end: `2026-10-25T15:10:51.721900Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.session.lifecycle.input.json](context/iterm-orchestrator.session.lifecycle.input.json)

### Assertions

| Name | Status |
|---|---|
| both_sessions_recorded | **PASS** |

### Metrics

- `durationMs`: 815

### Published context

- `ticketSession`: `sess-ticket-0001`
- `doneSession`: `sess-done-0002`

**Node-process stdout**: [node-logs/iterm-orchestrator.session.lifecycle.stdout.log](node-logs/iterm-orchestrator.session.lifecycle.stdout.log)

---

## `iterm-orchestrator.session.reopen-after-restart` — **PASS**

executor start: `2026-10-25T15:11:20.161686Z`

executor end: `2026-10-25T15:11:26.637292Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.session.reopen-after-restart.input.json](context/iterm-orchestrator.session.reopen-after-restart.input.json)

### Assertions

| Name | Status |
|---|---|
| lost_session_inactive | **PASS** |
| lost_session_on_agenda | **PASS** |
| reopen_resumes_by_id | **PASS** |
| reopen_in_its_directory | **PASS** |
| session_active_again | **PASS** |
| reopen_recorded | **PASS** |
| check_not_rerun_on_restart | **PASS** |

### Metrics

- `durationMs`: 5731

**Node-process stdout**: [node-logs/iterm-orchestrator.session.reopen-after-restart.stdout.log](node-logs/iterm-orchestrator.session.reopen-after-restart.stdout.log)

---

## `iterm-orchestrator.session.state-machine` — **PASS**

executor start: `2026-10-25T15:10:51.745032Z`

executor end: `2026-10-25T15:10:52.088354Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.session.state-machine.input.json](context/iterm-orchestrator.session.state-machine.input.json)

### Assertions

| Name | Status |
|---|---|
| bound_to_pane | **PASS** |
| one_prompt | **PASS** |
| one_stop | **PASS** |
| went_active_then_stopped | **PASS** |
| stopped_then_completed | **PASS** |
| completed_at_set | **PASS** |
| persisted_under_session_id | **PASS** |
| provisional_pane_record_gone | **PASS** |
| cwd_from_hook | **PASS** |
| no_review_states | **PASS** |
| linked_to_project | **PASS** |

### Metrics

- `durationMs`: 93

**Node-process stdout**: [node-logs/iterm-orchestrator.session.state-machine.stdout.log](node-logs/iterm-orchestrator.session.state-machine.stdout.log)

---

## `iterm-orchestrator.sessions.stay-bound` — **PASS**

executor start: `2026-10-25T15:11:04.268891Z`

executor end: `2026-10-25T15:11:17.574792Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.sessions.stay-bound.input.json](context/iterm-orchestrator.sessions.stay-bound.input.json)

### Assertions

| Name | Status |
|---|---|
| children_have_no_record | **PASS** |
| no_provisional_record_for_the_tab | **PASS** |
| parent_keeps_its_tab | **PASS** |
| codex_thread_stays_on_its_own_tab | **PASS** |
| codex_hooks_deactivate_nothing | **PASS** |
| codex_hook_stop_not_double_counted | **PASS** |
| both_closed_by_decision | **PASS** |
| claude_prompt_revives_the_same_record | **PASS** |
| codex_resume_revives_the_same_record | **PASS** |
| no_new_records_on_revival | **PASS** |

### Metrics

- `durationMs`: 13073

**Node-process stdout**: [node-logs/iterm-orchestrator.sessions.stay-bound.stdout.log](node-logs/iterm-orchestrator.sessions.stay-bound.stdout.log)

---

## `iterm-orchestrator.user.precedence` — **PASS**

executor start: `2026-10-25T15:10:52.648761Z`

executor end: `2026-10-25T15:10:57.046954Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.user.precedence.input.json](context/iterm-orchestrator.user.precedence.input.json)

### Assertions

| Name | Status |
|---|---|
| refused_right_after_user_prompt | **PASS** |
| refused_busy_pane | **PASS** |
| accepted_after_quiet_period | **PASS** |
| nothing_typed_when_refused | **PASS** |
| typed_when_accepted | **PASS** |

### Metrics

- `durationMs`: 4155

**Node-process stdout**: [node-logs/iterm-orchestrator.user.precedence.stdout.log](node-logs/iterm-orchestrator.user.precedence.stdout.log)

---

## `iterm-orchestrator.workspace.seeded` — **PASS**

executor start: `2026-10-25T15:10:48.224254Z`

executor end: `2026-10-25T15:10:50.647439Z`

spawn exit code: 0

**Input context**: [context/iterm-orchestrator.workspace.seeded.input.json](context/iterm-orchestrator.workspace.seeded.input.json)

### Assertions

| Name | Status |
|---|---|
| daemon_sees_panes | **PASS** |
| actions_zero_delay | **PASS** |
| worktree_created | **PASS** |

### Metrics

- `durationMs`: 2182

### Published context

- `panes`: `["P-TICKET", "P-DONE", "P-IDLE", "P-WAIT", "P-WT", "P-SHELL"]`

**Node-process stdout**: [node-logs/iterm-orchestrator.workspace.seeded.stdout.log](node-logs/iterm-orchestrator.workspace.seeded.stdout.log)

---
