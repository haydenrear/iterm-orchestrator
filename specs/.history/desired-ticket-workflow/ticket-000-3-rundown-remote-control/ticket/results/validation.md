Issue #3 validation

- cargo test: 61 passed (plus isolated lifecycle child test).
- Rundown TLC: 229 generated / 78 distinct states; no errors.
- Container graph: all 16 steps passed, run 20261025-141324.
- Binary diagnosis: native Claude 2.1.310 versus shadowing Homebrew 2.1.187; API requires >=2.1.280.
- Live Claude authentication/app connectivity not exercised; fake iTerm verifies tab behavior.
