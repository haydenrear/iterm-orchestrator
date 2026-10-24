# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: on completion the daemon records each action and leaves judgement to the agent.

The ticket session finished without close-out: its actions are pending (on the agenda), not
nudged or notified by the daemon. The done session did its close-out: satisfied from markers.
Both completions are announced to the user as "done".
"""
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
    agenda = t.api("GET", "/agenda")
    queued = {i["title"].split(" on ")[0] for i in agenda if i["kind"] == "action" and i["session"] == tid}
    contacts = t.wait_until(lambda: "docs pass (claude) completed" in t.read_file("/iterm-orchestrator/contacts.log")
                            and t.read_file("/iterm-orchestrator/contacts.log"), what="done notifications")
    return t.finish(NodeResult, SPEC.id, {
        "ticket_actions_pending_for_agent": all(ticket["actions"][a]["status"] == "pending" for a in FLAGGED),
        "ticket_actions_on_agenda": FLAGGED <= queued,
        "ticket_state_completed": ticket["state"] == "completed",
        "done_actions_satisfied": all(done["actions"][a]["status"] == "satisfied" for a in ("self_improvement", "tickets_opened")),
        "done_no_bug_attribution_outside_tla_repo": "bug_attribution" not in done["actions"],
        "daemon_typed_no_close_out": not any("self-improvement review" in str(w) for w in t.writes()),
        "user_told_ticket_done": "ticket 12 (claude) completed its work" in contacts,
        "user_told_docs_done": "docs pass (claude) completed its work" in contacts,
    })


if __name__ == "__main__":
    main()
