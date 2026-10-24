# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: a pane showing a permission question is classified waiting_for_user and the
user is contacted about it, including when it was already waiting when iterm-orchestrator first saw it."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.attention.waiting").kind("assertion").depends_on("iterm-orchestrator.workspace.seeded")
        .tags("iterm-orchestrator", "attention").timeout("30s"))


@node(SPEC)
def main(ctx):
    pane = t.wait_until(lambda: next((p for p in t.api("GET", "/panes") if p["id"] == "P-WAIT"), None), what="P-WAIT")
    contacted = t.wait_until(lambda: "deploy (claude) needs you" in t.read_file("/iterm-orchestrator/contacts.log"), timeout=10, what="contact")
    return t.finish(NodeResult, SPEC.id, {"classified_waiting": pane["state"] == "waiting_for_user", "user_contacted": bool(contacted)})


if __name__ == "__main__":
    main()
