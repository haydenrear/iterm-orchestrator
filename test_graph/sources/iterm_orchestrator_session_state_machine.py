# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: the session record in ~/.iterm-orchestrator/sessions is the state machine the hooks describe."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.session.state-machine").kind("assertion").depends_on("iterm-orchestrator.session.lifecycle")
        .tags("iterm-orchestrator", "sessions").timeout("30s"))


@node(SPEC)
def main(ctx):
    sid = ctx.get("iterm-orchestrator.session.lifecycle", "ticketSession")
    r = t.session(sid)
    path = [(h["from"], h["to"]) for h in r["history"]]
    files = t.dexec("ls /iterm-orchestrator/sessions")
    return t.finish(NodeResult, SPEC.id, {
        "bound_to_pane": r["pane_id"] == "P-TICKET",
        "one_prompt": r["user_prompts"] == 1,
        "one_stop": len(r["stops"]) == 1,
        "went_active_then_stopped": ("active", "stopped") in path,
        "stopped_then_completed": ("stopped", "completed") in path,
        "completed_at_set": bool(r["completed_at"]),
        "persisted_under_session_id": f"{sid}.json" in files,
        "provisional_pane_record_gone": "pane_P-TICKET.json" not in files,
        "cwd_from_hook": r["cwd"] == "/work/tla-repo",
        "no_review_states": not ({"reviewing", "reviewed"} & {s for p in path for s in p}),
        "linked_to_project": t.wait_until(lambda: t.session(sid).get("project"), what="project link") == "github.com/acme/tla-repo",
    })


if __name__ == "__main__":
    main()
