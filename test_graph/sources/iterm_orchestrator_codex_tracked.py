# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: Codex is first class without hooks. A Codex tab is bound to the thread Codex itself
recorded (its state database and rollout), by cwd and process start time; new rollout lines become
turns (user prompt, finished turn with its last message), the session links to its project, its
transcript is readable, and closing the tab then reopening resumes the thread by id.
"""
from __future__ import annotations

import datetime
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.codex.tracked").kind("assertion").depends_on("iterm-orchestrator.projects.deduped")
        .tags("iterm-orchestrator", "codex").timeout("90s").side_effects("fs:tmp"))

TID = "01a1cafe-0000-7000-8000-00000000c0de"
ROLLOUT = f"/codex-home/sessions/2026/10/24/rollout-2026-10-24T10-00-00-{TID}.jsonl"


def line(kind: str, payload: dict) -> str:
    return json.dumps({"timestamp": datetime.datetime.utcnow().isoformat() + "Z", "type": kind, "payload": payload})


@node(SPEC)
def main(ctx):
    now = datetime.datetime.now(datetime.timezone.utc)
    started = (now - datetime.timedelta(minutes=30)).isoformat()
    ms = int((now - datetime.timedelta(minutes=29)).timestamp() * 1000)
    t.put_file(ROLLOUT, "\n".join([
        line("session_meta", {"id": TID, "session_id": TID, "cwd": "/work/plain-repo", "thread_source": "user"}),
        line("response_item", {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "wire the upload retry"}]}),
    ]) + "\n")
    # Another, older thread in the same directory: the start time must pick the right one.
    t.dexec(f"""sqlite3 /codex-home/state_5.sqlite "
      CREATE TABLE IF NOT EXISTS threads (id TEXT PRIMARY KEY, rollout_path TEXT, cwd TEXT, title TEXT, first_user_message TEXT,
        git_branch TEXT, source TEXT, created_at INTEGER, updated_at INTEGER, created_at_ms INTEGER, updated_at_ms INTEGER,
        archived INTEGER DEFAULT 0, agent_path TEXT, thread_source TEXT);
      INSERT OR REPLACE INTO threads VALUES ('{TID}', '{ROLLOUT}', '/work/plain-repo', 'Upload retry', 'wire the upload retry', 'main', 'cli', 0, 0, {ms}, {ms}, 0, NULL, 'user');
      INSERT OR REPLACE INTO threads VALUES ('old-thread', '/nope.jsonl', '/work/plain-repo', 'Old', 'old', 'main', 'cli', 0, 0, {ms - 86400000 * 3}, {ms + 1000}, 0, NULL, 'user');"
    """)
    panes = t.panes_file()
    panes.append({"id": "P-CODEX", "name": "upload retry (codex)", "tty": "/dev/fake9", "processing": False, "at_prompt": True,
                  "cwd": "/work/plain-repo", "command": "codex", "screen": "› \n", "started_at": started})
    t.set_panes(panes)
    bound = t.wait_until(lambda: t.session(TID), timeout=30, what="codex tab bound to its thread")
    # The user sends a turn; Codex finishes it.
    t.dexec(f"cat >> {ROLLOUT}", input="\n".join([
        line("event_msg", {"type": "task_started", "turn_attribution": {"turn_trigger": "user"}}),
        line("event_msg", {"type": "task_complete", "last_agent_message": "Upload retry merged. Closes #21"}),
    ]) + "\n")
    done = t.wait_until(lambda: (s := t.session(TID))["stops"] and s, timeout=30, what="codex turn recorded")
    transcript = t.api("GET", f"/transcript?session={TID}&turns=5")
    t.set_panes([p for p in t.panes_file() if p["id"] != "P-CODEX"])
    t.wait_until(lambda: t.session(TID)["state"] == "inactive", what="codex session inactive")
    r = t.api("POST", f"/sessions/{TID}/reopen", {})
    tab = next((p for p in t.panes_file() if p["id"] == r["pane"]), {})
    return t.finish(NodeResult, SPEC.id, {
        "bound_to_the_thread_it_started": bound["pane_id"] == "P-CODEX" and bound["provider"] == "codex",
        "transcript_is_the_rollout": bound["transcript_path"] == ROLLOUT,
        "linked_to_project": t.wait_until(lambda: t.session(TID).get("project"), what="project") == "github.com/acme/widget",
        "turn_became_prompt_and_stop": done["user_prompts"] >= 1 and len(done["stops"]) == 1,
        "completion_detected_from_rollout": done["state"] == "completed" and "Closes #21" in (done["last_message"] or ""),
        "transcript_readable": any("wire the upload retry" in x["text"] for x in transcript["turns"]),
        "reopen_resumes_the_thread": tab.get("command") == f"codex resume {TID}",
    })


if __name__ == "__main__":
    main()
