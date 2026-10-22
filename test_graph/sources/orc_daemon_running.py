# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Testbed: a fresh orc daemon container, ~/.orc at /orc, panes scripted through /fake."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import orc_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("orc.daemon.running").kind("testbed").depends_on("orc.image.built")
        .tags("orc", "docker").timeout("120s").side_effects("net:local"))


@node(SPEC)
def main(ctx):
    stale = t.sh("docker", "ps", "-aq", "--filter", f"label={t.LABEL}").stdout.split()
    if stale:
        t.sh("docker", "rm", "-f", *stale)
    t.sh("docker", "run", "-d", "--name", t.CONTAINER, "--label", t.LABEL,
         "-p", "127.0.0.1::47621", ctx.get("orc.image.built", "image") or t.IMAGE)
    health = t.wait_until(lambda: t.api("GET", "/status"), timeout=60, what="daemon /status")
    layout = t.dexec("ls /orc /orc/actions /orc/prompts")
    return t.finish(NodeResult, SPEC.id, {
        "status_answers": isinstance(health, dict) and "panes" in health,
        "home_has_actions": "self_improvement.toml" in layout,
        "home_has_prompts": "scheduled_review.md" in layout,
        "home_has_agent_instructions": "CLAUDE.md" in layout,
    }, container=t.CONTAINER, baseUrl=t.base_url())


if __name__ == "__main__":
    main()
