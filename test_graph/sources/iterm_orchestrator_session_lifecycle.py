# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Action: drive two Claude sessions through prompt -> tools -> stop with a completion message,
exactly as Claude Code hooks would. P-TICKET finishes without any close-out; P-DONE finishes
after writing deferred findings and opening issues."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.session.lifecycle").kind("action").depends_on("iterm-orchestrator.workspace.seeded")
        .tags("iterm-orchestrator").timeout("60s").side_effects("net:local"))

RUNS = {
    "P-TICKET": ("sess-ticket-0001", "/work/tla-repo", [
        "Implementing ticket 12.", "Tests pass. PR #12 rebase-merged into main. Closes #12"]),
    "P-DONE": ("sess-done-0002", "/work/plain-repo", [
        "Wrote specs/results/deferred/T-2.yaml with the findings; ## Skill changes proposed: none met.",
        "Ran gh issue create for the follow-up.", "Docs PR merged. Closes #13"]),
}


@node(SPEC)
def main(ctx):
    for pane, (sid, cwd, lines) in RUNS.items():
        tr = f"/work/transcripts/{pane}.jsonl"
        t.hook(pane, "SessionStart", sid, cwd, tr)
        t.hook(pane, "UserPromptSubmit", sid, cwd, tr)
        t.hook(pane, "PostToolUse", sid, cwd, tr)
        body = t.read_file(tr) + "".join(t.transcript_line("assistant", l) + "\n" for l in lines)
        t.put_file(tr, body)
        t.update_pane(pane, processing=False, at_prompt=True, screen="> \n")
        t.hook(pane, "Stop", sid, cwd, tr)
    states = {sid: t.wait_until(lambda s=sid: t.session(s)["state"] != "active" and t.session(s), what=f"{sid} to leave active")["state"]
              for sid, _, _ in RUNS.values()}
    return t.finish(NodeResult, SPEC.id, {"both_sessions_recorded": len(states) == 2},
                    ticketSession="sess-ticket-0001", doneSession="sess-done-0002")


if __name__ == "__main__":
    main()
