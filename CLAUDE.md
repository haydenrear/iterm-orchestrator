# iterm-orchestrator

Rust `iterm-orchestrator` daemon/CLI. Read `README.md` for the product; this file is how to change it safely.

## Before changing behaviour

- **The split:** the daemon keeps facts and enforces safety; the agent judges. New behaviour that
  needs judgement is a prompt + an action (`~/.iterm-orchestrator/actions`, built-ins in
  `config.rs`), not Rust. Rust is for facts, state, the agenda, the clock and the guards.
- **Program model:** `specs/program_model/Internal.tla` models panes, the session state machine
  (inactive, closure decisions, harvest), action recording, and the user-precedence write guard;
  `Attention.tla` models waiting-pane announcement. The action -> code map is
  `spec_manifest.yaml` `actions:`. Update the model when you change any of those, then run TLC
  with a hard 120s budget (`run_tlc.sh` does not enforce it; Internal currently ~27s):
  `perl -e 'alarm 120; exec @ARGV' ~/.skill-manager/plugins/tla-spec-dev/skills/spec-double-2/scripts/run_tlc.sh specs/program_model/Internal.tla specs/program_model/Internal.cfg`
  (and the same for `Attention`).
- **Diagram:** `specs/program_model/docs/session_state_machine.dot` mirrors `SessionState::can_go`.

## Validating

- `cargo test` for pure logic.
- Behaviour: the `itermOrchestratorContainer` test graph runs the daemon in Docker with the fake iTerm backend
  (`ITERM_ORCHESTRATOR_ITERM=fake`) and a stand-in agent (`docker/fake-agent.sh`, which uses the
  real MCP tools), so it never touches your iTerm2:
  `~/.skill-manager/plugins/tla-spec-dev/skills/test-graph/scripts/run.py itermOrchestratorContainer`
  On a red node read `test_graph/build/validation-reports/<run>/report.md` and resume with
  `--resume-from-build <dir> --resume-from-node <id>` before rerunning the whole graph.

## Before closing a ticket

Attribute every defect you hit in `specs/results/attribution.yaml`: a CATCH row anchored to
`Internal.<Action>` or `UNMODELED/<bin>`, with channel and pin. Add REACH/BLIND rows when you add
an invariant or a graph node.

Claude model compatibility errors after `claude update`: compare `~/.local/bin/claude --version`
with `/opt/homebrew/bin/claude --version`. launchd previously preferred the older Homebrew
copy. Agent commands now prefer the native installation explicitly.

Remote tab ownership is the persisted pane ID in agent/live.json. A title prefix is not
permission to close a tab: users can rename owned tabs and use similar titles elsewhere.
