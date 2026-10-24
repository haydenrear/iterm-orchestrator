# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Testbed: a fresh iterm-orchestrator daemon container, ~/.iterm-orchestrator at /iterm-orchestrator, panes scripted through /fake."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.daemon.running").kind("testbed").depends_on("iterm-orchestrator.image.built")
        .tags("iterm-orchestrator", "docker").timeout("120s").side_effects("net:local"))


@node(SPEC)
def main(ctx):
    stale = t.sh("docker", "ps", "-aq", "--filter", f"label={t.LABEL}").stdout.split()
    if stale:
        t.sh("docker", "rm", "-f", *stale)
    t.sh("docker", "run", "-d", "--name", t.CONTAINER, "--label", t.LABEL,
         "-p", "127.0.0.1::47621", ctx.get("iterm-orchestrator.image.built", "image") or t.IMAGE)
    health = t.wait_until(lambda: t.api("GET", "/status"), timeout=60, what="daemon /status")
    layout = t.dexec("ls /iterm-orchestrator /iterm-orchestrator/actions /iterm-orchestrator/prompts")
    si_log = t.dexec("git -C /iterm-orchestrator/self-improvement log --oneline", check=False)
    return t.finish(NodeResult, SPEC.id, {
        "status_answers": isinstance(health, dict) and "panes" in health,
        "home_has_actions": "self_improvement.toml" in layout,
        "home_has_prompts": all(p in layout for p in ("periodic_check.md", "daily_rundown.md", "project_review.md", "self_improvement_query.md")),
        "home_has_closure_action": "closure.toml" in layout,
        "self_improvement_is_a_git_repo": "Initialise self-improvement repository" in si_log,
        "home_has_agent_instructions": "CLAUDE.md" in layout,
    }, container=t.CONTAINER, baseUrl=t.base_url())


if __name__ == "__main__":
    main()
