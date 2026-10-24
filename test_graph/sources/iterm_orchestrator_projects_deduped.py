# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: sessions link to projects deduped by GitHub repository.

The feature worktree and a second clone of acme/widget are one project; tla-repo is another; the
zsh pane in /work (no repository) is none. The project's transcripts include a session the daemon
never saw, exclude a sibling directory whose Claude slug shares the prefix, and are searchable.
Registering the clone registers the one widget project.
"""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.projects.deduped").kind("assertion").depends_on("iterm-orchestrator.session.lifecycle")
        .tags("iterm-orchestrator", "projects").timeout("60s").side_effects("net:local"))

WIDGET = "github.com/acme/widget"


@node(SPEC)
def main(ctx):
    wt = "/work/plain-repo-worktrees/feature"
    t.hook("P-WT", "SessionStart", "sess-wt-0004", wt, "/work/transcripts/P-WT.jsonl")
    t.hook("P-WT", "UserPromptSubmit", "sess-wt-0004", wt, "/work/transcripts/P-WT.jsonl")
    wts = t.wait_until(lambda: t.session("sess-wt-0004").get("project") and t.session("sess-wt-0004"), what="worktree session linked")
    did = ctx.get("iterm-orchestrator.session.lifecycle", "doneSession")
    done = t.wait_until(lambda: t.session(did).get("project") and t.session(did), what="done session linked")
    reg = t.api("POST", "/projects/register", {"project": "/work/widget-clone"})
    projects = {p["key"]: p for p in t.api("GET", "/projects")}
    widget = projects.get(WIDGET, {})
    full = t.api("GET", f"/project?key=acme/widget")["project"]
    ts = t.api("GET", f"/project/transcripts?key=acme/widget")
    hits = t.api("GET", f"/project/search?key=acme/widget&q=flaky%20retry")
    return t.finish(NodeResult, SPEC.id, {
        "worktree_session_in_widget": wts["project"] == WIDGET,
        "worktree_and_branch_recorded": wts.get("worktree") == wt and wts.get("branch") == "feature",
        "root_session_in_widget": done["project"] == WIDGET and done.get("worktree") is None,
        "exactly_two_projects": set(projects) == {WIDGET, "github.com/acme/tla-repo"},
        "clone_registered_the_same_project": reg["key"] == WIDGET and widget.get("registered") is True,
        "both_clones_are_roots": set(full["roots"]) == {"/work/plain-repo", "/work/widget-clone"},
        "worktree_subsumed": wt in full["worktrees"],
        "unseen_session_transcript_found": any(x["session_id"] == "sess-old-0009" for x in ts),
        "worktree_transcript_found": any(x["session_id"] == "sess-wt-old-0010" for x in ts),
        "sibling_slug_excluded": not any(x["session_id"] == "sess-sibling-0011" for x in ts),
        "search_finds_unseen_session": any(h["session_id"] == "sess-old-0009" for h in hits),
    }, widget=WIDGET)


if __name__ == "__main__":
    main()
