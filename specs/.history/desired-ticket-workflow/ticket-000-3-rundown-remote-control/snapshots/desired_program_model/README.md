# Program Model

Accepted whole-program TLA+ model for this repository. It is the semantic
baseline for future ticket workflows. This scaffold is the minimum: placeholders
to replace with the repository's real state, actions and invariants.

## The baseline

| File | Purpose |
| --- | --- |
| `Core.tla` | shared constants and helper operators |
| `Internal.tla` / `Internal.cfg` | the program state machine and its finite model |
| `spec_manifest.yaml` | ports, invariants, finite model, budgets, onboarding status |

A baseline is done when TLC passes on `Internal.tla` and the model names the
real state, actions and invariants of this program. Keep it small: model the
boundary that matters for the ticket at hand, not every subsystem.

## Adding the optional layer later

`tla-spec-dev scaffold project --full` adds the External view, generated-case
adapters, effect providers and Test Graph bindings. None of it is required.
Add it when the project wants cases generated from the model and run against
real adapters; `references/testgraph_adapters.md` describes that layer.

## Validate

```bash
scripts/run_tlc.sh specs/program_model/Internal.tla specs/program_model/Internal.cfg
tla-spec-dev --spec-root specs analyze complexity specs/program_model/Internal.tla specs/program_model/Internal.cfg
```

Budgets in `spec_manifest.yaml` carry documented defaults. Nothing needs
agreeing before you model; change a value only if `analyze complexity` warns
on it, and note why.

Use `specs/current` and `specs/desired_program_model` only after this
baseline exists and a later ticket needs a planned destination. First onboarding
should not create those directories.
