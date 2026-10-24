# /// script
# requires-python = ">=3.10"
# dependencies = ["testgraphsdk"]
#
# [tool.uv.sources]
# testgraphsdk = { path = "../sdk/python", editable = true }
# ///
"""Assertion: `iterm-orchestrator mcp` speaks MCP over stdio and its tools reach the live daemon state."""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "support"))
import iterm_orchestrator_tg as t  # noqa: E402
from testgraphsdk import NodeResult, NodeSpec, node  # noqa: E402

import json  # noqa: E402

SPEC = (NodeSpec("iterm-orchestrator.mcp.contract").kind("assertion").depends_on("iterm-orchestrator.session.lifecycle")
        .tags("iterm-orchestrator", "mcp").timeout("30s"))


@node(SPEC)
def main(ctx):
    sid = ctx.get("iterm-orchestrator.session.lifecycle", "ticketSession")
    reqs = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/list"},
        {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "get_session", "arguments": {"id": sid}}},
        {"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "read_transcript", "arguments": {"session": sid, "turns": 1}}},
        {"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "no_such_tool", "arguments": {}}},
        {"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "register_action", "arguments": {
            "name": "docs_check", "on": "session_inactive", "mode": "agent", "delay_secs": 0,
            "description": "When a session goes inactive, check its docs were updated.",
            "prompt_text": "Check that the session updated the docs it touched."}}},
        {"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "list_actions", "arguments": {}}},
        {"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": {"name": "agenda", "arguments": {}}},
        {"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "disk_report", "arguments": {}}},
    ]
    out = t.dexec("iterm-orchestrator mcp", input="".join(json.dumps(r) + "\n" for r in reqs))
    by_id = {m["id"]: m for m in map(json.loads, out.splitlines()) if "id" in m}
    tools = {x["name"] for x in by_id[2]["result"]["tools"]}
    session_text = by_id[3]["result"]["content"][0]["text"]
    transcript_text = by_id[4]["result"]["content"][0]["text"]
    layout = t.dexec("ls /iterm-orchestrator/actions /iterm-orchestrator/prompts")
    return t.finish(NodeResult, SPEC.id, {
        "initialize_names_server": by_id[1]["result"]["serverInfo"]["name"] == "iterm-orchestrator",
        "no_reply_to_notification": len(by_id) == 9,
        "core_tools_listed": {"list_sessions", "get_session", "read_transcript", "nudge", "set_session_action", "write_memory"} <= tools,
        "orchestrator_tools_listed": {"agenda", "list_projects", "project_transcripts", "decide_session", "reopen_session",
                                      "query_session", "record_harvest", "spawn_agent", "open_issue", "register_action", "send_report"} <= tools,
        "register_action_writes_files": "docs_check.toml" in layout and "docs_check.md" in layout,
        "registered_action_listed": "docs_check" in by_id[7]["result"]["content"][0]["text"],
        "agenda_tool_answers": not by_id[8]["result"]["isError"],
        "disk_report_answers": not by_id[9]["result"]["isError"] and "volumes" in by_id[9]["result"]["content"][0]["text"],
        "get_session_reads_daemon": sid in session_text and not by_id[3]["result"]["isError"],
        "read_transcript_returns_last_turn": "Closes #12" in transcript_text,
        "unknown_tool_is_error": by_id[5]["result"]["isError"] is True,
    })


if __name__ == "__main__":
    main()
