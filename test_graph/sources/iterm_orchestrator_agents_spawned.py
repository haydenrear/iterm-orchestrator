# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: spawn_agent creates a worktree off the project and starts an agent in a new tab; the
new session is tracked and subsumed into the project like any other worktree session."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.agents.spawned").kind("assertion").depends_on("iterm-orchestrator.projects.deduped")
        .tags("iterm-orchestrator", "projects").timeout("90s").side_effects("fs:tmp"))


@node(SPEC)
def main(ctx):
    r = t.api("POST", "/spawn", {"project": "acme/widget", "task": "Review PR #12 and post the review", "branch": "agent/review-12"})
    wt = r["worktree"]
    tab = next((p for p in t.panes_file() if p["id"] == r["pane"]), {})
    session = t.wait_until(lambda: next((s for s in t.api("GET", "/sessions") if s.get("pane_id") == r["pane"] and s.get("project")), None),
                           timeout=30, what="spawned session tracked")
    project = t.api("GET", "/project?key=acme/widget")["project"]
    branches = t.dexec("git -C /work/plain-repo branch --list 'agent/*'")
    return t.finish(NodeResult, SPEC.id, {
        "worktree_next_to_root": wt == "/work/plain-repo-worktrees/agent-review-12",
        "branch_created": "agent/review-12" in branches,
        "tab_runs_agent_with_task": tab.get("command", "").startswith("claude ") and "Review PR #12" in tab.get("command", ""),
        "tab_in_worktree": tab.get("cwd") == wt,
        "spawn_recorded_on_project": any(s["worktree"] == wt for s in project["spawned"]),
        "spawned_session_in_project": session["project"] == "github.com/acme/widget" and session.get("worktree") == wt,
    })


if __name__ == "__main__":
    main()
