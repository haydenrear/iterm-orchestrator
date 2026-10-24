# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Fixture: git repos, transcripts, zero-delay actions, and six scripted panes.

Repos (GitHub remotes, no network: projects key by slug):
  /work/tla-repo                 acme/tla-repo, a tla-spec-dev repo (has specs/)
  /work/plain-repo               acme/widget
  /work/plain-repo-worktrees/feature   a linked worktree of acme/widget (branch feature)
  /work/widget-clone             a second clone of acme/widget

Panes:
P-TICKET  claude in tla-repo, will complete WITHOUT close-out
P-DONE    claude in plain-repo, will complete WITH self-improvement + tickets
P-IDLE    claude in plain-repo, idle at its prompt (user precedence; later lost to a restart)
P-WAIT    claude in plain-repo, showing a permission question
P-WT      claude in the feature worktree
P-SHELL   plain zsh in /work (not a git repo: no project)

Claude transcripts for the widget project are also seeded under $ITERM_ORCHESTRATOR_CLAUDE_PROJECTS,
including one from a session the daemon never saw.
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
    {"id": "P-WT", "name": "feature work (claude)", "tty": "/dev/fake6", "processing": False, "at_prompt": True,
     "cwd": "/work/plain-repo-worktrees/feature", "command": "claude", "screen": "> \n"},
    {"id": "P-SHELL", "name": "zsh", "tty": "/dev/fake5", "processing": False, "at_prompt": True,
     "cwd": "/work", "command": "-zsh", "screen": "% "},
]


GIT_SETUP = """
set -e
g() { git -c user.name=t -c user.email=t@localhost "$@"; }
for r in tla-repo plain-repo; do mkdir -p /work/$r; cd /work/$r; g init -q -b main; echo "# $r" > README.md; g add -A; g commit -qm init; done
mkdir -p /work/tla-repo/specs
git -C /work/tla-repo remote add origin git@github.com:acme/tla-repo.git
git -C /work/plain-repo remote add origin https://github.com/acme/widget.git
git -C /work/plain-repo worktree add -q -b feature /work/plain-repo-worktrees/feature
git clone -q /work/plain-repo /work/widget-clone
git -C /work/widget-clone remote set-url origin git@github.com:acme/widget.git
"""

OLD_TRANSCRIPTS = [
    ("/work/plain-repo", "sess-old-0009", "fix the flaky retry in the upload test, again"),
    ("/work/plain-repo-worktrees/feature", "sess-wt-old-0010", "feature branch: wire the new endpoint"),
    ("/work/plain-repo-other", "sess-sibling-0011", "unrelated sibling repo with a confusable slug"),
]


@node(SPEC)
def main(ctx):
    t.dexec(GIT_SETUP)
    t.dexec("mkdir -p /work/transcripts")
    for path, sid, text in OLD_TRANSCRIPTS:
        d = "/claude-projects/" + "".join(c if c.isalnum() else "-" for c in path)
        line = json.dumps({"type": "user", "cwd": path, "message": {"content": text}})
        t.put_file(f"{d}/{sid}.jsonl", line + "\n")
    # Zero-delay copies of the built-in actions so assertions do not wait 20s.
    for name in ("self_improvement", "tickets_opened", "bug_attribution"):
        text = t.read_file(f"/iterm-orchestrator/actions/{name}.toml").replace("delay_secs = 20", "delay_secs = 0")
        t.put_file(f"/iterm-orchestrator/actions/{name}.toml", text)
    for pid in ("P-TICKET", "P-DONE", "P-IDLE", "P-WAIT", "P-WT"):
        t.put_file(f"/work/transcripts/{pid}.jsonl", t.transcript_line("user", "start") + "\n")
    t.set_panes(PANES)
    seen = t.wait_until(lambda: len(t.api("GET", "/panes")) == len(PANES), what="daemon to see all panes")
    actions = t.read_file("/iterm-orchestrator/actions/self_improvement.toml")
    branches = t.dexec("git -C /work/plain-repo worktree list")
    return t.finish(NodeResult, SPEC.id, {"daemon_sees_panes": bool(seen), "actions_zero_delay": "delay_secs = 0" in actions,
                                          "worktree_created": "plain-repo-worktrees/feature" in branches},
                    panes=json.dumps([p["id"] for p in PANES]))


if __name__ == "__main__":
    main()
