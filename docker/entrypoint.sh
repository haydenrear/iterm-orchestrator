#!/bin/sh
set -eu
mkdir -p "$ITERM_ORCHESTRATOR_HOME" "$ITERM_ORCHESTRATOR_FAKE_ITERM_DIR"
[ -f "$ITERM_ORCHESTRATOR_HOME/config.toml" ] || cp /seed/config.toml "$ITERM_ORCHESTRATOR_HOME/config.toml"
[ -f "$ITERM_ORCHESTRATOR_FAKE_ITERM_DIR/sessions.json" ] || echo '[]' > "$ITERM_ORCHESTRATOR_FAKE_ITERM_DIR/sessions.json"
iterm-orchestrator init >/dev/null
exec iterm-orchestrator daemon
