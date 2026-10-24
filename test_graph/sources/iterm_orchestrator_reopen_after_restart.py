# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: work survives a restart. The daemon is stopped, a session's pane does not come back
(as after a reboot or iTerm2 crash), and the daemon restarts: the session is inactive "not reopened
after restart", on the agenda, and reopen_session brings it back in a new tab with
`claude --resume <id>` in its directory. The check schedule does not re-run on restart.
"""
from __future__ import annotations

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.session.reopen-after-restart").kind("assertion")
        .depends_on("iterm-orchestrator.session.closure", "iterm-orchestrator.schedule.runs", "iterm-orchestrator.agents.spawned", "iterm-orchestrator.codex.tracked",
                    "iterm-orchestrator.user.precedence", "iterm-orchestrator.attention.waiting")
        .tags("iterm-orchestrator", "recovery").timeout("120s").side_effects("fs:tmp"))

SID = "sess-idle-0003"


@node(SPEC)
def main(ctx):
    t.hook("P-IDLE", "SessionStart", SID, "/work/plain-repo", "/work/transcripts/P-IDLE.jsonl")
    t.wait_until(lambda: t.session(SID)["state"] != "inactive", what="idle session recorded")
    hourly_before = t.dexec("git -C /iterm-orchestrator/self-improvement log --format=%s | grep -c '^check ' || true").strip()
    t.sh("docker", "stop", "-t", "5", t.CONTAINER)
    _write_stopped([p for p in _read_stopped() if p["id"] != "P-IDLE"])
    t.sh("docker", "start", t.CONTAINER)
    t.wait_until(lambda: t.api("GET", "/status"), timeout=60, what="daemon back")
    lost = t.wait_until(lambda: t.session(SID)["state"] == "inactive" and t.session(SID), what="session marked not reopened")
    agenda = t.api("GET", "/agenda")
    r = t.api("POST", f"/sessions/{SID}/reopen", {})
    tab = next((p for p in t.panes_file() if p["id"] == r["pane"]), {})
    back = t.session(SID)
    hourly_after = t.dexec("git -C /iterm-orchestrator/self-improvement log --format=%s | grep -c '^check ' || true").strip()
    return t.finish(NodeResult, SPEC.id, {
        "lost_session_inactive": "not reopened after restart" in (lost.get("inactive_reason") or ""),
        "lost_session_on_agenda": any(i["kind"] == "inactive_session" and i["session"] == SID for i in agenda),
        "reopen_resumes_by_id": tab.get("command") == f"claude --resume {SID}",
        "reopen_in_its_directory": tab.get("cwd") == "/work/plain-repo",
        "session_active_again": back["state"] == "active" and back["pane_id"] == r["pane"],
        "reopen_recorded": any(x["target"] == "reopen" for x in back["restarts"]),
        "check_not_rerun_on_restart": hourly_before == hourly_after,
    })


def _read_stopped() -> list[dict]:
    import io
    import tarfile
    raw = t.sh_bytes("docker", "cp", f"{t.CONTAINER}:/fake/sessions.json", "-")
    with tarfile.open(fileobj=io.BytesIO(raw)) as tar:
        return json.loads(tar.extractfile("sessions.json").read())


def _write_stopped(panes: list[dict]) -> None:
    import tempfile
    with tempfile.TemporaryDirectory() as d:
        p = Path(d) / "sessions.json"
        p.write_text(json.dumps(panes, indent=2))
        t.sh("docker", "cp", str(p), f"{t.CONTAINER}:/fake/sessions.json")


if __name__ == "__main__":
    main()
