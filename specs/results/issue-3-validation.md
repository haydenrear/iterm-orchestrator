Issue #3 validation

- cargo test: 61 passed, including isolated fake-iTerm tab lifecycle coverage.
- TLC Rundown.tla/Rundown.cfg: 229 generated, 78 distinct states, no errors.
- itermOrchestratorContainer: all 16 steps passed on final code, run 20261025-141659.
- Logs identified Claude 2.1.187 selected by launchd PATH; native install is 2.1.310, above the API's 2.1.280 minimum.
- Real Claude authentication and app connectivity were not exercised; fake iTerm checks restore, replacement, unrelated tabs, headless opt-out and Remote Control command flags.
