#!/bin/sh
# Stand-in for `claude -p --resume <id> --fork-session`: answers the self-improvement query.
cat > /dev/null
printf 'OUTCOME: session %s finished\nDANGLING: none\nDEFECTS: none\nFRICTION: the test graph says hi\nPROPOSALS: none\n' "$ITERM_ORCHESTRATOR_SESSION"
