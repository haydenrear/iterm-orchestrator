# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Evidence: daemon log, ~/.iterm-orchestrator session records, ledger events, fake iTerm writes; then remove
the container."""
from __future__ import annotations

import shutil
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.evidence").kind("evidence")
        .depends_on("iterm-orchestrator.session.reopen-after-restart", "iterm-orchestrator.session.state-machine")
        .tags("iterm-orchestrator").timeout("60s").side_effects("fs:tmp"))


@node(SPEC)
def main(ctx):
    out = ctx.report_dir / "iterm-orchestrator-evidence"
    out.mkdir(parents=True, exist_ok=True)
    (out / "daemon.log").write_text(t.sh("docker", "logs", t.CONTAINER, check=False).stderr)
    (out / "events.json").write_text(t.sh("curl", "-s", "-H", f"x-iterm-orchestrator-token: {t.TOKEN}", t.base_url() + "/events?limit=500").stdout)
    (out / "writes.jsonl").write_text(t.read_file("/fake/writes.jsonl"))
    (out / "contacts.log").write_text(t.read_file("/iterm-orchestrator/contacts.log"))
    for d in ("sessions", "projects", "self-improvement"):
        t.sh("docker", "cp", f"{t.CONTAINER}:/iterm-orchestrator/{d}", str(out / d))
    shutil.rmtree(out / "self-improvement" / ".git", ignore_errors=True)
    (out / "self-improvement.log").write_text(t.dexec("git -C /iterm-orchestrator/self-improvement log --stat", check=False))
    t.sh("docker", "rm", "-f", t.CONTAINER)
    r = NodeResult.pass_(SPEC.id)
    for f in sorted(out.rglob("*")):
        if f.is_file():
            r = r.artifact("iterm-orchestrator", str(f))
    return r.assertion("container_removed", t.sh("docker", "ps", "-aq", "--filter", f"label={t.LABEL}").stdout.strip() == "")


if __name__ == "__main__":
    main()
