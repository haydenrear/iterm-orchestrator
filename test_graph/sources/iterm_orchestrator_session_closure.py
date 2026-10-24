# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: a closed pane makes its session inactive, never closed; only the user's decision
closes it; a harvest is collected once, through a forked query of the session.

Also: the action the agent registered over MCP (docs_check, on session_inactive) is tracked on the
session automatically.
"""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.session.closure").kind("assertion")
        .depends_on("iterm-orchestrator.actions.on-completion", "iterm-orchestrator.mcp.contract", "iterm-orchestrator.projects.deduped")
        .tags("iterm-orchestrator", "sessions").timeout("60s").side_effects("fs:tmp"))


@node(SPEC)
def main(ctx):
    did = ctx.get("iterm-orchestrator.session.lifecycle", "doneSession")
    t.set_panes([p for p in t.panes_file() if p["id"] != "P-DONE"])
    inactive = t.wait_until(lambda: t.session(did)["state"] == "inactive" and t.session(did), what="session inactive")
    tracked = t.wait_until(lambda: {"closure", "docs_check"} <= set(t.session(did)["actions"]) and t.session(did), what="inactive actions")
    agenda1 = t.api("GET", "/agenda")
    decided = t.api("POST", f"/sessions/{did}/decision", {"decision": "close", "note": "done with it"})
    project = t.api("GET", "/project?key=acme/widget")["project"]
    agenda2 = t.api("GET", "/agenda")
    answer = t.api("POST", f"/sessions/{did}/query", {})
    harvest = t.api("POST", f"/sessions/{did}/harvest", {"detail": "self-improvement/projects/x/sessions.md"})
    again = t.api("POST", f"/sessions/{did}/harvest", {"detail": "again"}, ok_statuses=(400,))
    project2 = t.api("GET", "/project?key=acme/widget")["project"]
    agenda3 = t.api("GET", "/agenda")
    kinds = lambda a: {(i["kind"], i["session"]) for i in a}
    return t.finish(NodeResult, SPEC.id, {
        "pane_gone_means_inactive_not_closed": inactive["state"] == "inactive" and inactive["inactive_reason"] == "pane closed",
        "closure_action_pending_for_agent": tracked["actions"]["closure"]["status"] == "pending",
        "registered_action_tracked_automatically": tracked["actions"]["docs_check"]["status"] == "pending",
        "agenda_asks_about_inactive_session": ("inactive_session", did) in kinds(agenda1),
        "decision_closes": decided["state"] == "closed",
        "project_harvest_pending": did in project["self_improvement"]["pending"],
        "agenda_lists_harvest": ("harvest", did) in kinds(agenda2) and ("inactive_session", did) not in kinds(agenda2),
        "query_reaches_session": f"session {did} finished" in answer["answer"],
        "harvest_recorded": harvest["project"] == "github.com/acme/widget",
        "second_harvest_refused": "already harvested" in str(again),
        "project_harvest_moved_to_harvested": did in project2["self_improvement"]["harvested"] and not project2["self_improvement"]["pending"],
        "agenda_clear_of_harvest": ("harvest", did) not in kinds(agenda3),
    })


if __name__ == "__main__":
    main()
