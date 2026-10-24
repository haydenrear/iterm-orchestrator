# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Fixture: repos, transcripts, zero-delay actions, and five scripted panes.

P-TICKET  claude, working in a tla-spec-dev repo (has specs/), will complete WITHOUT close-out
P-DONE    claude, working in a plain repo, will complete WITH self-improvement + tickets
P-IDLE    claude, idle at its prompt (target for user-precedence checks)
P-WAIT    claude, showing a permission question
P-SHELL   plain zsh
"""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

import json  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.workspace.seeded").kind("fixture").depends_on("iterm-orchestrator.daemon.running")
        .tags("iterm-orchestrator").timeout("60s").side_effects("fs:tmp"))

PANES = [
    {"id": "P-TICKET", "name": "ticket 12 (claude)", "tty": "/dev/fake1", "processing": True, "at_prompt": False,
     "cwd": "/work/tla-repo", "command": "claude", "screen": "● Read(specs/program_model/Core.tla)\n  Read 80 lines\n"},
    {"id": "P-DONE", "name": "docs pass (claude)", "tty": "/dev/fake2", "processing": True, "at_prompt": False,
     "cwd": "/work/plain-repo", "command": "claude", "screen": "● Edit(README.md)\n  Updated 4 lines\n"},
    {"id": "P-IDLE", "name": "planning (claude)", "tty": "/dev/fake3", "processing": False, "at_prompt": True,
     "cwd": "/work/plain-repo", "command": "claude", "screen": "> \n"},
    {"id": "P-WAIT", "name": "deploy (claude)", "tty": "/dev/fake4", "processing": True, "at_prompt": False,
     "cwd": "/work/plain-repo", "command": "claude", "screen": "● Bash(helm upgrade iterm-orchestrator)\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n"},
    {"id": "P-SHELL", "name": "zsh", "tty": "/dev/fake5", "processing": False, "at_prompt": True,
     "cwd": "/work", "command": "-zsh", "screen": "% "},
]


@node(SPEC)
def main(ctx):
    t.dexec("mkdir -p /work/tla-repo/specs /work/plain-repo /work/transcripts")
    # Zero-delay copies of the built-in actions so assertions do not wait 20s.
    for name in ("self_improvement", "tickets_opened", "bug_attribution"):
        text = t.read_file(f"/iterm-orchestrator/actions/{name}.toml").replace("delay_secs = 20", "delay_secs = 0")
        t.put_file(f"/iterm-orchestrator/actions/{name}.toml", text)
    for pid in ("P-TICKET", "P-DONE", "P-IDLE", "P-WAIT"):
        t.put_file(f"/work/transcripts/{pid}.jsonl", t.transcript_line("user", "start") + "\n")
    t.set_panes(PANES)
    seen = t.wait_until(lambda: len(t.api("GET", "/panes")) == len(PANES), what="daemon to see all panes")
    actions = t.read_file("/iterm-orchestrator/actions/self_improvement.toml")
    return t.finish(NodeResult, SPEC.id, {"daemon_sees_panes": bool(seen), "actions_zero_delay": "delay_secs = 0" in actions},
                    panes=json.dumps([p["id"] for p in PANES]))


if __name__ == "__main__":
    main()
