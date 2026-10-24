# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Action + assertion: when a pane disappears from iTerm2, its session record moves to closed."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.pane.closed").kind("assertion").depends_on("iterm-orchestrator.actions.on-completion", "iterm-orchestrator.mcp.contract")
        .tags("iterm-orchestrator", "sessions").timeout("30s").side_effects("fs:tmp"))


@node(SPEC)
def main(ctx):
    did = ctx.get("iterm-orchestrator.session.lifecycle", "doneSession")
    t.set_panes([p for p in t.panes_file() if p["id"] != "P-DONE"])
    r = t.wait_until(lambda: t.session(did)["state"] == "closed" and t.session(did), what="session closed")
    return t.finish(NodeResult, SPEC.id, {"session_closed": r["state"] == "closed", "closed_at_set": bool(r["closed_at"])})


if __name__ == "__main__":
    main()
