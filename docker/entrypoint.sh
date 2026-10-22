#!/bin/sh
set -eu
mkdir -p "$ORC_HOME" "$ORC_FAKE_ITERM_DIR"
[ -f "$ORC_HOME/config.toml" ] || cp /seed/config.toml "$ORC_HOME/config.toml"
[ -f "$ORC_FAKE_ITERM_DIR/sessions.json" ] || echo '[]' > "$ORC_FAKE_ITERM_DIR/sessions.json"
orc init >/dev/null
exec orc daemon
