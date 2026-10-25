# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Remote-mode HTTP lifecycle in its own container. Fake iTerm exposes tab commands;
Claude itself is not launched. Tests ownership, attach, replacement and stale liveness."""
import shlex
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t
from testgraphsdk import NodeResult, NodeSpec, node

SPEC = (NodeSpec("iterm-orchestrator.remote.lifecycle").kind("assertion")
        .depends_on("iterm-orchestrator.image.built")
        .tags("iterm-orchestrator", "remote").timeout("150s").side_effects("net:local", "fs:tmp"))

@node(SPEC)
def main(ctx):
    original = t.CONTAINER
    t.CONTAINER = "iterm-orchestrator-remote-tg"
    t.sh("docker", "rm", "-f", t.CONTAINER, check=False)
    try:
        t.sh("docker", "run", "-d", "--name", t.CONTAINER, "--label", t.LABEL,
             "-p", "127.0.0.1::47621", "--entrypoint", "/bin/sh", t.IMAGE, "-c", "sleep 300")
        t.put_file("/iterm-orchestrator/config.toml", '''
[server]
bind = "0.0.0.0"
port = 47621
token = "iterm-orchestrator-test-token"
[agent]
provider = "claude"
mode = "remote"
[watcher]
poll_secs = 1
[invariants]
docker_health = false
[contact]
channels = []
[[schedule]]
name = "daily"
at = "21:00"
prompt = "daily_rundown"
enabled = false
timeout_secs = 1
''')
        t.put_file("/fake/sessions.json", "[]")
        t.sh("docker", "exec", t.CONTAINER, "iterm-orchestrator", "init")
        t.sh("docker", "exec", "-d", t.CONTAINER, "sh", "-c", "iterm-orchestrator daemon >/remote.log 2>&1")
        t.wait_until(lambda: t.api("GET", "/status"), timeout=30, what="remote daemon")
        panes = t.wait_until(lambda: t.panes_file(), timeout=15, what="startup remote tab")
        first = panes[0]
        live = t.api("GET", "/agent/live")["live"]
        checks = {
            "startup_restores_one_tab": len(panes) == 1 and live["pane"] == first["id"],
            "command_enables_remote_control": "--remote-control" in first["command"] and "--strict-mcp-config" in first["command"],
        }
        first["name"] = "renamed rundown"
        unrelated = {"id": "USER", "name": "iterm-orchestrator project work", "command": "user shell", "at_prompt": True}
        t.set_panes([unrelated, first])
        attached = t.api("POST", "/agent/attach", {})
        checks["attach_uses_owned_id_after_rename"] = attached.get("pane") == first["id"]
        t.api("POST", "/schedules/daily/run", {})
        replacement = t.wait_until(lambda: (r if (r := t.api("GET", "/agent/live")["live"]) and r["pane"] != first["id"] else None), timeout=15, what="replacement tab")
        ids = {p["id"] for p in t.panes_file()}
        checks["renamed_previous_tab_closed"] = first["id"] not in ids
        checks["similar_title_user_tab_preserved"] = "USER" in ids
        # A saved transcript proves this conversation actually started.
        t.put_file(replacement["transcript"], t.transcript_line("assistant", "Saved rundown") + "\n")
        t.set_panes([p for p in t.panes_file() if p["id"] != replacement["pane"]])
        checks["closed_tab_is_not_live"] = t.api("GET", "/agent/live")["live"] is None
        # Attach must restore the same conversation, and concurrent requests must create one tab.
        with ThreadPoolExecutor(max_workers=4) as pool:
            restored = list(pool.map(lambda _: t.api("POST", "/agent/attach", {}), range(4)))
        current = t.api("GET", "/agent/live")["live"]
        panes = t.panes_file()
        checks["concurrent_attach_creates_one_tab"] = len({r["pane"] for r in restored}) == 1 and len(panes) == 2
        checks["restoration_resumes_conversation"] = current["session_id"] == replacement["session_id"] and "--resume" in next(p["command"] for p in panes if p["id"] == current["pane"])
        t.set_panes([p for p in panes if p["id"] != current["pane"]])
        t.dexec("rm -- " + shlex.quote(current["transcript"]))
        t.api("POST", "/agent/attach", {})
        fresh = t.api("GET", "/agent/live")["live"]
        checks["missing_transcript_starts_fresh"] = fresh["session_id"] != current["session_id"]
        return t.finish(NodeResult, SPEC.id, checks)
    finally:
        t.sh("docker", "rm", "-f", t.CONTAINER, check=False)
        t.CONTAINER = original

if __name__ == "__main__":
    main()
