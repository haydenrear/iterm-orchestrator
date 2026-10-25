Issue #3 validation

- cargo test: 72 passed, including isolated fake-iTerm tab lifecycle coverage.
- TLC Rundown.tla/Rundown.cfg: 229 generated, 78 distinct states, no errors.
- itermOrchestratorContainer: all 17 steps passed on final code, run 20261025-142006.
- Logs identified Claude 2.1.187 selected by launchd PATH; native install is 2.1.310, above the API's 2.1.280 minimum.
- Real Claude authentication and app connectivity were not exercised; fake iTerm checks restore, replacement, unrelated tabs, headless opt-out and Remote Control command flags.

Rebased onto main 213a6c6 after PR #4 landed; retained foreground hook identity filtering and all session-lifecycle model changes. Repeated Rust tests and the full graph on the integrated result.
