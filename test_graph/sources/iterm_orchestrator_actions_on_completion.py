# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: completed sessions get every configured action judged from their transcript.
The ticket without close-out is flagged for all three (bug attribution because its repo has
specs/); the session that did its close-out is marked satisfied and is NOT notified."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.actions.on-completion").kind("assertion").depends_on("iterm-orchestrator.session.lifecycle")
        .tags("iterm-orchestrator", "actions").timeout("60s"))

FLAGGED = {"self_improvement", "tickets_opened", "bug_attribution"}


@node(SPEC)
def main(ctx):
    tid = ctx.get("iterm-orchestrator.session.lifecycle", "ticketSession")
    did = ctx.get("iterm-orchestrator.session.lifecycle", "doneSession")
    ticket = t.wait_until(lambda: FLAGGED <= set(t.session(tid)["actions"]) and t.session(tid), what="ticket actions")
    done = t.wait_until(lambda: {"self_improvement", "tickets_opened"} <= set(t.session(did)["actions"]) and t.session(did), what="done actions")
    contacts = t.read_file("/iterm-orchestrator/contacts.log")
    return t.finish(NodeResult, SPEC.id, {
        "ticket_actions_notified": all(ticket["actions"][a]["status"] == "notified" for a in FLAGGED),
        "ticket_state_reviewing": ticket["state"] == "reviewing",
        "done_actions_satisfied": all(done["actions"][a]["status"] == "satisfied" for a in ("self_improvement", "tickets_opened")),
        "done_no_bug_attribution_outside_tla_repo": "bug_attribution" not in done["actions"],
        "user_contacted_about_ticket": "self_improvement: ticket 12" in contacts,
        "user_not_contacted_about_done": "docs pass" not in contacts,
    })


if __name__ == "__main__":
    main()
