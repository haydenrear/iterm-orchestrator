# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: the always-on clock. The hourly run started with the daemon; the daily run reviews
each registered project with a fresh agent (and only those), then writes the rundown, sends it
through the report channel (mail), and the daemon commits self-improvement/ after each step.

The agent here is docker/fake-agent.sh: it uses the real MCP tools and writes files like the real
agent; what it cannot show is the quality of a real agent's judgement.
"""
from __future__ import annotations

import datetime
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.schedule.runs").kind("assertion").depends_on("iterm-orchestrator.projects.deduped")
        .tags("iterm-orchestrator", "schedule").timeout("120s").side_effects("fs:tmp"))

SI = "/iterm-orchestrator/self-improvement"


def log() -> str:
    return t.dexec(f"git -C {SI} log --format=%s", check=False)


@node(SPEC)
def main(ctx):
    hourly = t.wait_until(lambda: t.read_file(f"{SI}/runs/hourly.txt"), timeout=30, what="hourly run at start")
    t.wait_until(lambda: "hourly " in log(), timeout=30, what="hourly commit")
    agenda = json.loads(t.read_file(f"{SI}/runs/hourly.agenda.json") or "{}")
    t.api("POST", "/schedules/daily/run", {})
    t.wait_until(lambda: t.read_file(f"{SI}/runs/daily.txt"), timeout=90, what="daily run")
    commits = t.wait_until(lambda: "daily " in log() and log(), timeout=30, what="daily commit")
    runs = t.dexec(f"ls {SI}/runs")
    review = t.read_file(f"{SI}/runs/project_review_github.com_acme_widget.txt")
    widget = t.api("GET", "/project?key=acme/widget")["project"]
    contacts = t.read_file("/iterm-orchestrator/contacts.log")
    today = datetime.date.today().isoformat()
    rundown = t.dexec(f"ls {SI}/daily", check=False)
    return t.finish(NodeResult, SPEC.id, {
        "hourly_ran_at_start": hourly.startswith("Hourly check"),
        "hourly_agent_used_mcp_agenda": "result" in agenda and not agenda["result"]["isError"],
        "registered_project_reviewed": review.startswith("Nightly project review for github.com/acme/widget"),
        "unregistered_project_not_reviewed": "tla-repo" not in runs,
        "review_wrote_project_notes": "reviewed" in t.read_file(f"{SI}/projects/github.com_acme_widget/log.md"),
        "last_review_marked": bool(widget["self_improvement"]["last_review_at"]),
        "rundown_written": rundown.strip() != "",
        "report_sent_by_mail_channel": "--channel mail Daily rundown" in contacts,
        "committed_review_and_rundown": "project review acme/widget" in commits and "daily " in commits,
    }, today=today)


if __name__ == "__main__":
    main()
