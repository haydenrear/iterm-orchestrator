# iterm-orchestrator

Rust `iterm-orchestrator` daemon/CLI. Read `README.md` for the product; this file is how to change it safely.

## Before changing behaviour

- **Program model:** `specs/program_model/Internal.tla` models panes, the session state machine,
  action judgement, the user-precedence write guard and attention announcement. The action -> code
  map is `spec_manifest.yaml` `actions:`. Update the model when you change any of those, then run
  TLC (120s budget, currently ~6s):
  `~/.skill-manager/plugins/tla-spec-dev/skills/spec-double-2/scripts/run_tlc.sh specs/program_model/Internal.tla specs/program_model/Internal.cfg`
- **Diagram:** `specs/program_model/docs/session_state_machine.dot` mirrors `SessionState::can_go`.

## Validating

- `cargo test` for pure logic.
- Behaviour: the `itermOrchestratorContainer` test graph runs the daemon in Docker with the fake iTerm backend
  (`ITERM_ORCHESTRATOR_ITERM=fake`), so it never touches your iTerm2:
  `~/.skill-manager/plugins/tla-spec-dev/skills/test-graph/scripts/run.py itermOrchestratorContainer`
  On a red node read `test_graph/build/validation-reports/<run>/report.md` and resume with
  `--resume-from-build <dir> --resume-from-node <id>` before rerunning the whole graph.

## Before closing a ticket

Attribute every defect you hit in `specs/results/attribution.yaml`: a CATCH row anchored to
`Internal.<Action>` or `UNMODELED/<bin>`, with channel and pin. Add REACH/BLIND rows when you add
an invariant or a graph node.
