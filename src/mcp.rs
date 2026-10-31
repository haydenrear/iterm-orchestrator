//! `iterm-orchestrator mcp`: a stdio MCP server exposing the orchestrator to the orchestrator agent (and to
//! any Claude Code session that loads it). Newline-delimited JSON-RPC; every tool is a thin
//! call to the daemon's HTTP API.

use anyhow::Result;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::client::Client;
use crate::config::Config;

pub const PROTOCOL_VERSION: &str = "2024-11-05";

pub fn tool_definitions() -> Vec<Value> {
    let s = |props: Value, required: Vec<&str>| json!({ "type": "object", "properties": props, "required": required });
    vec![
        json!({ "name": "list_panes", "description": "Every iTerm2 pane: id, name, provider, state, cwd, last change.", "inputSchema": s(json!({}), vec![]) }),
        json!({ "name": "read_screen", "description": "Current screen text of a pane (id prefix, 1-based index, or name fragment).", "inputSchema": s(json!({ "pane": { "type": "string" }, "lines": { "type": "integer", "default": 60 } }), vec!["pane"]) }),
        json!({ "name": "list_sessions", "description": "Agent session records from ~/.iterm-orchestrator/sessions: state machine, stops, pending actions.", "inputSchema": s(json!({ "state": { "type": "string", "description": "Filter: discovered|active|stopped|completed|reviewing|reviewed|closed" } }), vec![]) }),
        json!({ "name": "get_session", "description": "One session record in full (history, actions, restarts).", "inputSchema": s(json!({ "id": { "type": "string" } }), vec!["id"]) }),
        json!({ "name": "read_transcript", "description": "Tail of a session's conversation history (assistant and user turns).", "inputSchema": s(json!({ "session": { "type": "string", "description": "session id, or pane reference" }, "turns": { "type": "integer", "default": 20 } }), vec!["session"]) }),
        json!({ "name": "set_session_action", "description": "Record the outcome of an action on a session: pending|satisfied|nudged|notified|agent|done|skipped.", "inputSchema": s(json!({ "session": { "type": "string" }, "action": { "type": "string" }, "status": { "type": "string" }, "detail": { "type": "string" } }), vec!["session", "action", "status"]) }),
        json!({ "name": "send_to_pane", "description": "Type text, then Enter, into a pane. Refused when the agent is busy or the user was just typing, unless force. Takes about 1-2 s: in Claude/Codex/Gemini panes it re-reads the screen after Enter and presses Enter once more if the text is still in the composer. Returns written and submitted (true, false when the text still sat on the input line after the second Enter, or null when not checked: shell panes, short texts).", "inputSchema": s(json!({ "pane": { "type": "string" }, "text": { "type": "string" }, "force": { "type": "boolean", "default": false } }), vec!["pane", "text"]) }),
        json!({ "name": "nudge", "description": "Type a named prompt from ~/.iterm-orchestrator/prompts/ into an idle pane, then Enter. Returns written and submitted, as send_to_pane.", "inputSchema": s(json!({ "pane": { "type": "string" }, "prompt": { "type": "string" } }), vec!["pane", "prompt"]) }),
        json!({ "name": "notify", "description": "Reach the user through the configured contact channels.", "inputSchema": s(json!({ "subject": { "type": "string" }, "body": { "type": "string" } }), vec!["subject", "body"]) }),
        json!({ "name": "remind", "description": "Leave a reminder: fires after `in` (e.g. 30m) or when `when` holds (pane-idle:<pane>, session-complete:<pane>, pane-closed:<pane>, all-idle, docker-up).", "inputSchema": s(json!({ "text": { "type": "string" }, "in": { "type": "string" }, "when": { "type": "string" } }), vec!["text"]) }),
        json!({ "name": "close_pane", "description": "Close a finished pane (compaction). Its last message is kept in the ledger.", "inputSchema": s(json!({ "pane": { "type": "string" } }), vec!["pane"]) }),
        json!({ "name": "recover", "description": "docker: restart Docker Desktop. iterm / mac: save a relaunch plan and restart (needs yes).", "inputSchema": s(json!({ "target": { "type": "string" }, "yes": { "type": "boolean", "default": false } }), vec!["target"]) }),
        json!({ "name": "recent_events", "description": "The orchestrator ledger, newest first.", "inputSchema": s(json!({ "limit": { "type": "integer", "default": 40 } }), vec![]) }),
        json!({ "name": "read_memory", "description": "Read ~/.iterm-orchestrator/memory.md.", "inputSchema": s(json!({}), vec![]) }),
        json!({ "name": "write_memory", "description": "Append to (or replace) ~/.iterm-orchestrator/memory.md.", "inputSchema": s(json!({ "content": { "type": "string" }, "replace": { "type": "boolean", "default": false } }), vec!["content"]) }),
        json!({ "name": "read_prompt", "description": "Read a prompt from ~/.iterm-orchestrator/prompts/ by name.", "inputSchema": s(json!({ "name": { "type": "string" } }), vec!["name"]) }),
        json!({ "name": "list_actions", "description": "The configured session actions (the plugin system) from ~/.iterm-orchestrator/actions/.", "inputSchema": s(json!({}), vec![]) }),
        json!({ "name": "register_action", "description": "Add or replace a session action. The daemon then tracks it on every session automatically: when `on` fires it records the action (pending for mode agent) and puts it on the agenda.", "inputSchema": s(json!({ "name": { "type": "string" }, "on": { "type": "string", "description": "work_completed|stop|pane_idle|session_inactive|pane_closed" }, "description": { "type": "string" }, "prompt_text": { "type": "string", "description": "saved as prompts/<name>.md" }, "mode": { "type": "string", "default": "agent", "description": "agent|agent_now|nudge|notify" }, "satisfied_by": { "type": "array", "items": { "type": "string" }, "description": "transcript markers that mean it is already done" }, "only_in_repo_with": { "type": "array", "items": { "type": "string" } }, "delay_secs": { "type": "integer", "default": 20 } }), vec!["name", "on", "description", "prompt_text"]) }),
        json!({ "name": "agenda", "description": "The deterministic to-do list: inactive sessions awaiting a closure decision or reopen, sessions to harvest, pending session actions, projects due for review, active unregistered projects.", "inputSchema": s(json!({}), vec![]) }),
        json!({ "name": "list_projects", "description": "Projects, deduped by GitHub repository (worktrees and clones subsumed), with session counts by state and review status.", "inputSchema": s(json!({}), vec![]) }),
        json!({ "name": "get_project", "description": "One project in full: roots, worktrees, sessions, harvested/pending self-improvement, issues opened, agents spawned.", "inputSchema": s(json!({ "project": { "type": "string", "description": "key, owner/name, name, or a path" } }), vec!["project"]) }),
        json!({ "name": "register_project", "description": "Register (or unregister) a project for the nightly review. Only when the user asked.", "inputSchema": s(json!({ "project": { "type": "string", "description": "a path in the repository, or a project reference" }, "registered": { "type": "boolean", "default": true } }), vec!["project"]) }),
        json!({ "name": "project_transcripts", "description": "Every agent transcript (Claude Code, Codex) that ran in the project's directories, worktrees included, newest first; also sessions the daemon never saw.", "inputSchema": s(json!({ "project": { "type": "string" }, "since": { "type": "string", "description": "24h, 7d, or a date" }, "limit": { "type": "integer", "default": 50 } }), vec!["project"]) }),
        json!({ "name": "search_project", "description": "Case-insensitive search across a project's transcripts; one snippet per matching line.", "inputSchema": s(json!({ "project": { "type": "string" }, "query": { "type": "string" }, "since": { "type": "string" }, "limit": { "type": "integer", "default": 30 } }), vec!["project", "query"]) }),
        json!({ "name": "list_prs", "description": "Pull requests of a project's GitHub repository (gh).", "inputSchema": s(json!({ "project": { "type": "string" }, "state": { "type": "string", "default": "open" } }), vec!["project"]) }),
        json!({ "name": "get_pr", "description": "One pull request: body, files, reviews, comments, checks.", "inputSchema": s(json!({ "project": { "type": "string" }, "number": { "type": "integer" } }), vec!["project", "number"]) }),
        json!({ "name": "list_issues", "description": "Open issues of a project's GitHub repository, optionally searched.", "inputSchema": s(json!({ "project": { "type": "string" }, "search": { "type": "string" } }), vec!["project"]) }),
        json!({ "name": "open_issue", "description": "Open an issue in a project's repository. Returns the existing issue instead when an open one has the same title.", "inputSchema": s(json!({ "project": { "type": "string" }, "title": { "type": "string" }, "body": { "type": "string" }, "labels": { "type": "array", "items": { "type": "string" } }, "kind": { "type": "string", "default": "self-improvement" } }), vec!["project", "title", "body"]) }),
        json!({ "name": "decide_session", "description": "Record the USER's closure decision for a session: close (harvest its self-improvement findings first), close_skip, or keep. Never decide for the user.", "inputSchema": s(json!({ "session": { "type": "string" }, "decision": { "type": "string" }, "note": { "type": "string" } }), vec!["session", "decision"]) }),
        json!({ "name": "reopen_session", "description": "Reopen an inactive session in a new iTerm tab in its directory (claude --resume <id>, codex resume).", "inputSchema": s(json!({ "session": { "type": "string" } }), vec!["session"]) }),
        json!({ "name": "query_session", "description": "Ask a Claude Code session a question in a fork (it keeps its full context; the original conversation is untouched). Default prompt: self_improvement_query.", "inputSchema": s(json!({ "session": { "type": "string" }, "prompt": { "type": "string" }, "prompt_name": { "type": "string" } }), vec!["session"]) }),
        json!({ "name": "record_harvest", "description": "Mark a session's self-improvement findings as collected (once per session); `detail` says where they were written.", "inputSchema": s(json!({ "session": { "type": "string" }, "detail": { "type": "string" } }), vec!["session", "detail"]) }),
        json!({ "name": "spawn_agent", "description": "Create a worktree in a project (new branch off the default branch, or a PR's head with `pr`) and start an agent there in a new iTerm tab with `task`. Capped per day.", "inputSchema": s(json!({ "project": { "type": "string" }, "task": { "type": "string" }, "branch": { "type": "string" }, "pr": { "type": "integer" }, "provider": { "type": "string", "default": "claude" } }), vec!["project", "task"]) }),
        json!({ "name": "send_report", "description": "Send the daily rundown through the report channels (e-mail first).", "inputSchema": s(json!({ "subject": { "type": "string" }, "body": { "type": "string" } }), vec!["subject", "body"]) }),
        json!({ "name": "disk_report", "description": "Free space per volume and the largest things agents pile up: worktrees (merged or not), build outputs in tracked projects, agent transcripts, package caches, docker system df. Recommend cleanup; never delete.", "inputSchema": s(json!({}), vec![]) }),
        json!({ "name": "commit_self_improvement", "description": "Commit the self-improvement repository now with a message (the daemon also commits after every run).", "inputSchema": s(json!({ "message": { "type": "string" } }), vec!["message"]) }),
    ]
}

async fn call(client: &Client, name: &str, args: &Value) -> Result<Value> {
    let s = |k: &str| {
        args.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let b = |k: &str| args.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
    let n = |k: &str, d: u64| args.get(k).and_then(|v| v.as_u64()).unwrap_or(d);
    Ok(match name {
        "list_panes" => {
            let panes: Vec<Value> = client.get("/panes").await?;
            Value::Array(
                panes
                    .into_iter()
                    .map(|p| json!({ "id": p["id"], "name": p["name"], "provider": p["provider"], "state": p["state"], "cwd": p["cwd"], "last_change": p["last_change"], "agent_session_id": p["agent_session_id"], "completed_at": p["completed_at"] }))
                    .collect(),
            )
        }
        "read_screen" => {
            client
                .get(&format!(
                    "/screen/{}?lines={}",
                    urlenc(&s("pane")),
                    n("lines", 60)
                ))
                .await?
        }
        "list_sessions" => {
            client
                .get(&format!("/sessions?state={}", urlenc(&s("state"))))
                .await?
        }
        "get_session" => {
            client
                .get(&format!("/sessions/{}", urlenc(&s("id"))))
                .await?
        }
        "read_transcript" => {
            client
                .get(&format!(
                    "/transcript?session={}&turns={}",
                    urlenc(&s("session")),
                    n("turns", 20)
                ))
                .await?
        }
        "set_session_action" => {
            client
                .post(
                    &format!("/sessions/{}/action", urlenc(&s("session"))),
                    &json!({ "action": s("action"), "status": s("status"), "detail": s("detail") }),
                )
                .await?
        }
        "send_to_pane" => {
            client
                .post(
                    "/send",
                    &json!({ "pane": s("pane"), "text": s("text"), "force": b("force") }),
                )
                .await?
        }
        "nudge" => {
            client
                .post(
                    "/nudge",
                    &json!({ "pane": s("pane"), "prompt": s("prompt") }),
                )
                .await?
        }
        "notify" => {
            client
                .post(
                    "/notify",
                    &json!({ "subject": s("subject"), "body": s("body") }),
                )
                .await?
        }
        "remind" => {
            let secs = if s("in").is_empty() {
                None
            } else {
                Some(humantime::parse_duration(&s("in"))?.as_secs())
            };
            let when = if s("when").is_empty() {
                None
            } else {
                Some(s("when"))
            };
            client
                .post(
                    "/remind",
                    &json!({ "text": s("text"), "due_in_secs": secs, "condition": when }),
                )
                .await?
        }
        "close_pane" => client.post("/close", &json!({ "pane": s("pane") })).await?,
        "recover" => {
            client
                .post(
                    "/recover",
                    &json!({ "target": s("target"), "yes": b("yes") }),
                )
                .await?
        }
        "recent_events" => {
            client
                .get(&format!("/events?limit={}", n("limit", 40)))
                .await?
        }
        "read_memory" => client.get("/memory").await?,
        "write_memory" => {
            client
                .post(
                    "/memory",
                    &json!({ "content": s("content"), "replace": b("replace") }),
                )
                .await?
        }
        "read_prompt" => {
            client
                .get(&format!("/prompts/{}", urlenc(&s("name"))))
                .await?
        }
        "list_actions" => client.get("/actions").await?,
        "register_action" => client.post("/actions", args).await?,
        "agenda" => client.get("/agenda").await?,
        "list_projects" => client.get("/projects").await?,
        "get_project" => client.get(&format!("/project?key={}", urlenc(&s("project")))).await?,
        "register_project" => {
            client
                .post(
                    "/projects/register",
                    &json!({ "project": s("project"), "registered": args.get("registered").and_then(|v| v.as_bool()).unwrap_or(true) }),
                )
                .await?
        }
        "project_transcripts" => {
            client
                .get(&format!("/project/transcripts?key={}&since={}&limit={}", urlenc(&s("project")), urlenc(&s("since")), n("limit", 50)))
                .await?
        }
        "search_project" => {
            client
                .get(&format!("/project/search?key={}&q={}&since={}&limit={}", urlenc(&s("project")), urlenc(&s("query")), urlenc(&s("since")), n("limit", 30)))
                .await?
        }
        "list_prs" => {
            let state = if s("state").is_empty() { "open".to_string() } else { s("state") };
            client.get(&format!("/project/prs?key={}&state={}", urlenc(&s("project")), urlenc(&state))).await?
        }
        "get_pr" => client.get(&format!("/project/pr?key={}&number={}", urlenc(&s("project")), n("number", 0))).await?,
        "list_issues" => client.get(&format!("/project/issues?key={}&q={}", urlenc(&s("project")), urlenc(&s("search")))).await?,
        "open_issue" => client.post("/project/issue", args).await?,
        "decide_session" => {
            client
                .post(&format!("/sessions/{}/decision", urlenc(&s("session"))), &json!({ "decision": s("decision"), "note": s("note") }))
                .await?
        }
        "reopen_session" => client.post(&format!("/sessions/{}/reopen", urlenc(&s("session"))), &json!({})).await?,
        "query_session" => {
            client
                .post(&format!("/sessions/{}/query", urlenc(&s("session"))), &json!({ "prompt": s("prompt"), "prompt_name": s("prompt_name") }))
                .await?
        }
        "record_harvest" => client.post(&format!("/sessions/{}/harvest", urlenc(&s("session"))), &json!({ "detail": s("detail") })).await?,
        "spawn_agent" => client.post("/spawn", args).await?,
        "send_report" => client.post("/report", &json!({ "subject": s("subject"), "body": s("body") })).await?,
        "disk_report" => client.get("/disk").await?,
        "commit_self_improvement" => client.post("/self-improvement/commit", &json!({ "message": s("message") })).await?,
        other => anyhow::bail!("unknown tool {other}"),
    })
}

fn urlenc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn text_result(v: &Value, is_error: bool) -> Value {
    let text = match v {
        Value::String(s) => s.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    };
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

pub fn handle_request(method: &str, params: &Value) -> Option<Value> {
    match method {
        "initialize" => Some(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "iterm-orchestrator", "version": env!("CARGO_PKG_VERSION") }
        })),
        "ping" => Some(json!({})),
        "tools/list" => Some(json!({ "tools": tool_definitions() })),
        "resources/list" => Some(json!({ "resources": [] })),
        "prompts/list" => Some(json!({ "prompts": [] })),
        _ => {
            let _ = params;
            None
        }
    }
}

pub async fn serve(cfg: &Config) -> Result<()> {
    let client = Client::new(cfg);
    let stdin = BufReader::new(tokio::io::stdin());
    let mut stdout = tokio::io::stdout();
    let mut lines = stdin.lines();
    while let Some(line) = lines.next_line().await? {
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let id = req.get("id").cloned();
        let method = req
            .get("method")
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .to_string();
        let params = req.get("params").cloned().unwrap_or(Value::Null);
        if id.is_none() {
            continue; // notification
        }
        let response = if method == "tools/call" {
            let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call(&client, name, &args).await {
                Ok(v) => json!({ "jsonrpc": "2.0", "id": id, "result": text_result(&v, false) }),
                Err(e) => {
                    json!({ "jsonrpc": "2.0", "id": id, "result": text_result(&Value::String(format!("error: {e:#}")), true) })
                }
            }
        } else {
            match handle_request(&method, &params) {
                Some(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                None => {
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("method not found: {method}") } })
                }
            }
        };
        stdout
            .write_all(serde_json::to_string(&response)?.as_bytes())
            .await?;
        stdout.write_all(b"\n").await?;
        stdout.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialize_and_tools_list() {
        let init = handle_request("initialize", &json!({})).unwrap();
        assert_eq!(init["protocolVersion"], PROTOCOL_VERSION);
        let tools = handle_request("tools/list", &json!({})).unwrap();
        let names: Vec<&str> = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"list_sessions") && names.contains(&"write_memory"));
        for t in [
            "agenda",
            "list_projects",
            "decide_session",
            "query_session",
            "spawn_agent",
            "register_action",
            "send_report",
        ] {
            assert!(names.contains(&t), "missing tool {t}");
        }
        assert_eq!(names.len(), 36);
        assert!(handle_request("nope", &json!({})).is_none());
    }

    #[test]
    fn url_encoding() {
        assert_eq!(urlenc("w0t4p0:ABC def"), "w0t4p0%3AABC%20def");
    }
}
