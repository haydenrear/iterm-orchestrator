Issue #3 follow-up review

Fixed findings:

1. P1: title-prefix cleanup closed an unrelated similarly named user tab and left a renamed owned tab open. Ownership now follows the persisted pane ID.
2. P2: attach selected a similarly named user tab after the owned tab was renamed. Attach uses verified ownership and serializes tab mutations; concurrent calls produce one tab.
3. P2: agent/live reported a closed pane as live. The endpoint now checks iTerm's actual pane list.

Additional recovery checks: a closed tab resumes the saved conversation when its transcript exists; a session without a transcript starts fresh. Persistence uses atomic replacement and rolls back the new pane if saving ownership fails.

Evidence:

- Before fixes: graph run 20261025-150231 failed four remote-mode assertions. See remote-before.json.
- Final code: all 18 steps of itermOrchestratorContainer passed, run 20261025-151034. All nine remote assertions passed. See graph-report.md and remote-after.json.
- cargo test: 72 passed, including the isolated remote lifecycle child test.
- TLC Rundown: 229 generated / 78 distinct states, no errors; includes UserPanePreserved.

Scope: graph runs the real daemon and HTTP endpoints in isolated containers with FakeIterm. It validates ownership, tab lifecycle and launch arguments. It does not launch real Claude, verify sign-in, or prove Claude app connectivity. The host daemon was not changed.
