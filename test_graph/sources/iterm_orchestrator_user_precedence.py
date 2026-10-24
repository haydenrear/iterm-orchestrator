# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: iterm-orchestrator never types into a pane the user just used or one that is busy, and does
type once the user has been quiet for policy.user_quiet_secs (3s in the container config)."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

import time  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.user.precedence").kind("assertion").depends_on("iterm-orchestrator.workspace.seeded")
        .tags("iterm-orchestrator", "safety").timeout("60s").side_effects("net:local"))


@node(SPEC)
def main(ctx):
    tr = "/work/transcripts/P-IDLE.jsonl"
    t.hook("P-IDLE", "UserPromptSubmit", "sess-idle-0003", "/work/plain-repo", tr)
    refused_recent = t.api("POST", "/send", {"pane": "P-IDLE", "text": "iterm-orchestrator probe 1"})
    refused_busy = t.api("POST", "/send", {"pane": "P-WAIT", "text": "iterm-orchestrator probe busy"})
    time.sleep(4)
    accepted = t.api("POST", "/send", {"pane": "P-IDLE", "text": "iterm-orchestrator probe 2"})
    texts = [(w["id"], w["text"]) for w in t.writes()]
    return t.finish(NodeResult, SPEC.id, {
        "refused_right_after_user_prompt": refused_recent["written"] is False,
        "refused_busy_pane": refused_busy["written"] is False,
        "accepted_after_quiet_period": accepted["written"] is True,
        "nothing_typed_when_refused": ("P-IDLE", "iterm-orchestrator probe 1") not in texts and ("P-WAIT", "iterm-orchestrator probe busy") not in texts,
        "typed_when_accepted": ("P-IDLE", "iterm-orchestrator probe 2") in texts,
    })


if __name__ == "__main__":
    main()
