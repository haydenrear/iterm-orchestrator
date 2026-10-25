# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: a session goes inactive only when it has really left its tab, and new activity in
an inactive or closed session brings the same record back (issue #1).

- Claude: `claude -p` runs and forks started from inside a session inherit its ITERM_SESSION_ID
  but not its terminal. Their hooks (reported with no tty) never bind to the tab, and the tab's
  own session (the foreground agent on the tab's tty) stays on it.
- Codex: hooks run in Codex's shared app-server and carry the tab that started it. A hook for a
  thread bound to another tab is routed there, and nothing goes inactive.
- Resumed: a closed Claude session whose tab types again, and a closed Codex thread resumed in a
  new tab, are active again on their own record with the closure cleared.
"""
from __future__ import annotations

import datetime
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.sessions.stay-bound").kind("assertion").depends_on("iterm-orchestrator.codex.tracked")
        .tags("iterm-orchestrator", "codex").timeout("120s").side_effects("fs:tmp", "net:local"))

PARENT, CODEX_TAB, RESUME_TAB = "P-PARENT", "P-CX-COURT", "P-CX-RESUMED"
PARENT_SID = "sess-parent-71c7d564"
CHILDREN = ["sess-child-probe-d34450cf", "sess-child-fork-a3de0dce"]
TID = "01a16ff1-0000-7000-8000-00000000c0de"
CWD = "/work/agent-court"
ROLLOUT = f"/codex-home/sessions/2026/10/24/rollout-2026-10-24T18-04-39-{TID}.jsonl"
TRANSCRIPT = f"/work/transcripts/{PARENT}.jsonl"


def line(kind: str, payload: dict) -> str:
    return json.dumps({"timestamp": datetime.datetime.utcnow().isoformat() + "Z", "type": kind, "payload": payload})


def post(provider: str, pane: str, event: str, sid: str, cwd: str, transcript: str, agent: dict | None) -> None:
    body = {"provider": provider, "pane": f"w0t1p0:{pane}", "payload": {
        "hook_event_name": event, "session_id": sid, "cwd": cwd, "transcript_path": transcript}}
    if agent is not None:
        body["agent"] = agent
    t.api("POST", f"/hook/{provider}", body)


def ids() -> set[str]:
    return {s["id"] for s in t.api("GET", "/sessions")}


def wait_pane(pane: str) -> None:
    """Hooks for a pane the poller has not seen yet are orphans."""
    t.wait_until(lambda: pane in {p["id"] for p in t.api("GET", "/panes")}, what=f"{pane} polled")


def went_inactive(sid: str) -> bool:
    return any(h["to"] == "inactive" for h in t.session(sid)["history"])


@node(SPEC)
def main(ctx):
    now = datetime.datetime.now(datetime.timezone.utc)
    tab_agent = {"pid": 4242, "tty": "fake20", "foreground": True}
    child_agent = {"pid": 4343, "tty": None, "foreground": False}

    # ---- Claude: the tab's own session, then children that inherited its tab id.
    t.set_panes(t.panes_file() + [{"id": PARENT, "name": "orchestrator dev (claude)", "tty": "/dev/fake20",
                                   "processing": True, "at_prompt": False, "cwd": "/work/plain-repo",
                                   "command": "claude", "screen": "working\n"}])
    t.put_file(TRANSCRIPT, t.transcript_line("user", "fix the binding") + "\n")
    wait_pane(PARENT)
    for ev in ("SessionStart", "UserPromptSubmit"):
        post("claude", PARENT, ev, PARENT_SID, "/work/plain-repo", TRANSCRIPT, tab_agent)
    t.wait_until(lambda: PARENT_SID in ids(), what="parent session recorded")
    for child in CHILDREN:
        for ev in ("SessionStart", "UserPromptSubmit", "PostToolUse", "Stop", "SessionEnd"):
            post("claude", PARENT, ev, child, "/tmp/scratchpad/permprobe/home", f"/tmp/{child}.jsonl", child_agent)
    post("claude", PARENT, "PostToolUse", PARENT_SID, "/work/plain-repo", TRANSCRIPT, tab_agent)
    parent = t.session(PARENT_SID)
    after_children = ids()

    # ---- Codex: a thread in its own tab; its hooks arrive carrying PARENT's tab id.
    ms = int((now - datetime.timedelta(minutes=1)).timestamp() * 1000)
    t.put_file(ROLLOUT, line("session_meta", {"id": TID, "session_id": TID, "cwd": CWD, "thread_source": "user"}) + "\n")
    t.dexec(f"""sqlite3 /codex-home/state_5.sqlite "
      INSERT OR REPLACE INTO threads VALUES ('{TID}', '{ROLLOUT}', '{CWD}', 'Review migration plan', 'docs/MIGRATION_PLAN.md', 'main', 'vscode', 0, 0, {ms}, {ms}, 0, NULL, 'user');"
    """)
    t.set_panes(t.panes_file() + [{"id": CODEX_TAB, "name": "Review migration plan (codex)", "tty": "/dev/fake21",
                                   "processing": False, "at_prompt": True, "cwd": CWD, "command": "codex",
                                   "screen": "› \n", "started_at": (now - datetime.timedelta(minutes=1, seconds=5)).isoformat()}])
    bound = t.wait_until(lambda: TID in ids() and t.session(TID), timeout=30, what="codex tab bound")
    for _ in range(3):
        post("codex", PARENT, "PostToolUse", TID, CWD, ROLLOUT, child_agent)
        post("claude", PARENT, "PostToolUse", PARENT_SID, "/work/plain-repo", TRANSCRIPT, tab_agent)
    post("codex", PARENT, "Stop", TID, CWD, ROLLOUT, child_agent)
    codex = t.session(TID)
    parent2 = t.session(PARENT_SID)
    # Read before this node closes the tabs on purpose below.
    stayed_live = {sid: not went_inactive(sid) for sid in (PARENT_SID, TID)}

    # ---- Resumed: close both, decide close, then the user comes back to each.
    t.set_panes([p for p in t.panes_file() if p["id"] not in (PARENT, CODEX_TAB)])
    t.wait_until(lambda: t.session(PARENT_SID)["state"] == "inactive" and t.session(TID)["state"] == "inactive",
                 what="both inactive after their tabs closed")
    for sid in (PARENT_SID, TID):
        t.api("POST", f"/sessions/{sid}/decision", {"decision": "close_skip", "note": "test"})
    closed = {sid: t.session(sid)["state"] for sid in (PARENT_SID, TID)}
    # Claude: `claude --resume` in a tab, then a prompt.
    t.set_panes(t.panes_file() + [{"id": PARENT, "name": "orchestrator dev (claude)", "tty": "/dev/fake20",
                                   "processing": False, "at_prompt": True, "cwd": "/work/plain-repo",
                                   "command": "claude", "screen": "> \n"}])
    wait_pane(PARENT)
    post("claude", PARENT, "UserPromptSubmit", PARENT_SID, "/work/plain-repo", TRANSCRIPT, tab_agent)
    revived_claude = t.wait_until(lambda: (s := t.session(PARENT_SID))["state"] == "active" and s, what="claude revived")
    # Codex: `codex resume <id>` in a new tab; the thread moves again.
    t.set_panes(t.panes_file() + [{"id": RESUME_TAB, "name": "codex resume", "tty": "/dev/fake22",
                                   "processing": False, "at_prompt": True, "cwd": CWD, "command": f"codex resume {TID}",
                                   "screen": "› \n", "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat()}])
    t.wait_until(lambda: t.session(TID)["pane_id"] == RESUME_TAB, timeout=30, what="resumed thread bound to its new tab")
    prompts_before = t.session(TID)["user_prompts"]
    t.dexec(f"cat >> {ROLLOUT}", input=line("event_msg", {"type": "task_started", "turn_attribution": {"turn_trigger": "user"}}) + "\n")
    revived_codex = t.wait_until(lambda: (s := t.session(TID))["user_prompts"] > prompts_before and s, timeout=30,
                                 what="resumed codex turn recorded")
    all_ids = ids()

    return t.finish(NodeResult, SPEC.id, {
        "children_have_no_record": not any(c in after_children for c in CHILDREN),
        "no_provisional_record_for_the_tab": f"pane:{PARENT}" not in after_children,
        "parent_keeps_its_tab": parent["pane_id"] == PARENT and parent["state"] == "active" and stayed_live[PARENT_SID],
        "codex_thread_stays_on_its_own_tab": bound["pane_id"] == CODEX_TAB and codex["pane_id"] == CODEX_TAB,
        "codex_hooks_deactivate_nothing": codex["state"] == "active" and stayed_live[TID]
                                          and parent2["state"] == "active" and parent2["pane_id"] == PARENT,
        "codex_hook_stop_not_double_counted": codex["stops"] == [],
        "both_closed_by_decision": closed == {PARENT_SID: "closed", TID: "closed"},
        "claude_prompt_revives_the_same_record": revived_claude["closure"] is None and revived_claude["pane_id"] == PARENT,
        "codex_resume_revives_the_same_record": revived_codex["state"] == "active" and revived_codex["closure"] is None,
        "no_new_records_on_revival": not any(c in all_ids for c in CHILDREN) and f"pane:{RESUME_TAB}" not in all_ids,
    })


if __name__ == "__main__":
    main()
