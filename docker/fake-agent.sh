#!/bin/sh
# Stand-in for the orchestrator agent in the test container. Like the real one it reads its task
# on stdin, uses the iterm-orchestrator MCP tools, writes into self-improvement/, and leaves the
# commit to the daemon. It records each run as self-improvement/runs/<run>.txt (first task line).
set -eu
task=$(cat)
run=${ITERM_ORCHESTRATOR_RUN:-cli}
si="$ITERM_ORCHESTRATOR_HOME/self-improvement"
safe=$(printf '%s' "$run" | tr -c 'A-Za-z0-9_.-' '_')
mkdir -p "$si/runs"
printf '%s\n' "$task" | head -n 1 > "$si/runs/$safe.txt"
call() { # tool json-args
  printf '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}\n{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"%s","arguments":%s}}\n' "$1" "$2" \
    | iterm-orchestrator mcp | tail -n 1
}
call agenda '{}' > "$si/runs/$safe.agenda.json"
case "$run" in
  daily)
    mkdir -p "$si/daily"
    printf '# Daily rundown\n\n1. review PR #12\n' > "$si/daily/$(date +%F).md"
    call send_report '{"subject":"Daily rundown","body":"1. review PR #12"}' > "$si/runs/daily.report.json"
    ;;
  project_review*)
    printf '%s\n' "$task" | grep -o 'self-improvement/projects/[^/]*/' | head -n 1 > "$si/runs/$safe.dir"
    d="$ITERM_ORCHESTRATOR_HOME/$(cat "$si/runs/$safe.dir")"
    mkdir -p "$d" && printf -- '- %s reviewed\n' "$(date +%F)" >> "${d}log.md"
    ;;
esac
echo "fake agent ran $run"
