//! Agent hook ingestion. Claude Code (and Codex / Gemini hooks when present) POST their hook
//! payloads to the daemon together with `ITERM_SESSION_ID`, which pins the event to a pane.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::snapshot::Provider;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookEnvelope {
    #[serde(default)]
    pub provider: String,
    /// Raw `ITERM_SESSION_ID` (`w0t4p0:UUID`) or a bare UUID.
    #[serde(default)]
    pub pane: String,
    #[serde(default)]
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentEvent {
    pub at: DateTime<Utc>,
    pub provider: Provider,
    pub pane_id: String,
    pub event: String,
    pub session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub cwd: Option<String>,
    pub tool_name: Option<String>,
    pub prompt: Option<String>,
    pub message: Option<String>,
    /// Synthesized by the daemon (Codex rollout tailing), not delivered by a hook.
    #[serde(default)]
    pub synthetic: bool,
}

pub fn normalize_pane_id(raw: &str) -> String {
    raw.rsplit(':').next().unwrap_or(raw).trim().to_uppercase()
}

impl AgentEvent {
    pub fn from_envelope(env: &HookEnvelope, now: DateTime<Utc>) -> Self {
        let p = &env.payload;
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).map(String::from);
        let event = s("hook_event_name")
            .or_else(|| s("event"))
            .or_else(|| s("type"))
            .unwrap_or_else(|| "unknown".into());
        let transcript_path = s("transcript_path");
        // Codex runs the same plugin hooks; its transcripts are rollouts under ~/.codex.
        let provider = match &transcript_path {
            Some(t) if t.contains("/.codex/") || t.contains("/rollout-") => Provider::Codex,
            _ => Provider::parse(&env.provider),
        };
        AgentEvent {
            at: now,
            provider,
            pane_id: normalize_pane_id(&env.pane),
            event,
            session_id: s("session_id").or_else(|| s("sessionId")),
            transcript_path,
            cwd: s("cwd"),
            tool_name: s("tool_name"),
            prompt: s("prompt").or_else(|| s("user_prompt")),
            message: s("message").or_else(|| s("last_assistant_message")),
            synthetic: false,
        }
    }

    pub fn is_user_prompt(&self) -> bool {
        matches!(
            self.event.as_str(),
            "UserPromptSubmit" | "user_prompt" | "prompt"
        )
    }

    pub fn is_stop(&self) -> bool {
        matches!(
            self.event.as_str(),
            "Stop" | "stop" | "turn_complete" | "SessionEnd"
        )
    }
}

/// (role, text) of one transcript line: Claude Code (`type: user|assistant`, `message.content`) or
/// a Codex rollout (`response_item` messages; `task_complete.last_agent_message`).
pub fn line_turn(v: &serde_json::Value, with_tools: bool) -> Option<(String, String)> {
    let text_of = |content: &serde_json::Value, tools: bool| -> Vec<String> {
        match content {
            serde_json::Value::String(s) => vec![s.clone()],
            serde_json::Value::Array(items) => items
                .iter()
                .filter_map(|i| match i.get("type").and_then(|t| t.as_str()) {
                    Some("text") | Some("input_text") | Some("output_text") => {
                        i.get("text").and_then(|t| t.as_str()).map(String::from)
                    }
                    Some("tool_use") if tools => Some(format!(
                        "[tool_use {}]",
                        i.get("name").and_then(|n| n.as_str()).unwrap_or("?")
                    )),
                    Some("tool_result") if tools => Some("[tool_result]".into()),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        }
    };
    let (role, texts) = match v.get("type").and_then(|t| t.as_str())? {
        r @ ("assistant" | "user") => (
            r.to_string(),
            text_of(v.pointer("/message/content")?, with_tools),
        ),
        "response_item" => {
            let p = v.get("payload")?;
            match (
                p.get("type").and_then(|t| t.as_str()),
                p.get("role").and_then(|r| r.as_str()),
            ) {
                (Some("message"), Some(r @ ("assistant" | "user"))) => {
                    (r.to_string(), text_of(p.get("content")?, with_tools))
                }
                (Some("custom_tool_call") | Some("function_call"), _) if with_tools => (
                    "assistant".into(),
                    vec![format!(
                        "[tool_use {}]",
                        p.get("name").and_then(|n| n.as_str()).unwrap_or("?")
                    )],
                ),
                _ => return None,
            }
        }
        _ => return None,
    };
    let texts: Vec<String> = texts
        .into_iter()
        .filter(|t| !t.trim().is_empty() && !t.starts_with("<environment_context"))
        .collect();
    (!texts.is_empty()).then(|| (role, texts.join("\n")))
}

/// Last assistant text in a Claude Code JSONL transcript. Reads only the tail of the file.
pub fn last_assistant_message(path: &str, max_bytes: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(max_bytes);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = String::new();
    f.read_to_string(&mut buf).ok()?;
    let mut last: Option<String> = None;
    for line in buf.lines().skip(if start > 0 { 1 } else { 0 }) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(m) = v
            .pointer("/payload/last_agent_message")
            .and_then(|m| m.as_str())
            .filter(|_| {
                v.pointer("/payload/type").and_then(|t| t.as_str()) == Some("task_complete")
            })
        {
            last = Some(m.to_string());
            continue;
        }
        if let Some((role, text)) = line_turn(&v, false) {
            if role == "assistant" {
                last = Some(text);
            }
        }
    }
    last
}

/// The last `turns` user/assistant text turns of a Claude Code JSONL transcript.
pub fn transcript_turns(path: &str, turns: usize, max_bytes: u64) -> Vec<(String, String)> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return vec![];
    };
    let Ok(meta) = f.metadata() else {
        return vec![];
    };
    let start = meta.len().saturating_sub(max_bytes);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return vec![];
    }
    let mut buf = String::new();
    if f.read_to_string(&mut buf).is_err() {
        return vec![];
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for line in buf.lines().skip(if start > 0 { 1 } else { 0 }) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(turn) = line_turn(&v, true) {
            out.push(turn);
        }
    }
    let keep = out.len().saturating_sub(turns);
    out.drain(..keep);
    out
}

/// Whether any marker string appears in the transcript tail (cheap substring scan).
pub fn transcript_contains(path: &str, markers: &[String], max_bytes: u64) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = f.metadata() else { return false };
    let start = meta.len().saturating_sub(max_bytes);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    markers
        .iter()
        .any(|m| !m.is_empty() && text.contains(m.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn normalizes_pane_ids() {
        assert_eq!(normalize_pane_id("w0t4p0:abc-DEF"), "ABC-DEF");
        assert_eq!(normalize_pane_id("ABC"), "ABC");
    }

    #[test]
    fn envelope_to_event() {
        let env = HookEnvelope {
            provider: "claude".into(),
            pane: "w0t1p0:X".into(),
            payload: serde_json::json!({
                "hook_event_name": "Stop",
                "session_id": "s1",
                "transcript_path": "/tmp/t.jsonl",
                "cwd": "/repo"
            }),
        };
        let ev = AgentEvent::from_envelope(&env, Utc::now());
        assert!(ev.is_stop());
        assert_eq!(ev.pane_id, "X");
        assert_eq!(ev.cwd.as_deref(), Some("/repo"));
        assert_eq!(ev.provider, Provider::Claude);
    }

    #[test]
    fn reads_codex_rollouts() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rollout-x.jsonl");
        std::fs::write(&p, [
            r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"system stuff"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the login test"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"gh pr create"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Opened PR #20"}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"PR #20 open. Closes #20"}}"#,
        ].join("\n") + "\n").unwrap();
        let s = p.to_string_lossy().to_string();
        assert_eq!(
            last_assistant_message(&s, 1 << 20).as_deref(),
            Some("PR #20 open. Closes #20")
        );
        let turns = transcript_turns(&s, 10, 1 << 20);
        assert_eq!(
            turns.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(),
            vec!["user", "assistant", "assistant"]
        );
        assert_eq!(turns[0].1, "fix the login test");
        let env = HookEnvelope {
            provider: "claude".into(),
            pane: "X".into(),
            payload: serde_json::json!({"hook_event_name": "Stop", "transcript_path": s}),
        };
        assert_eq!(
            AgentEvent::from_envelope(&env, Utc::now()).provider,
            Provider::Codex
        );
    }

    #[test]
    fn reads_last_assistant_message_and_markers() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, r#"{{"type":"user","message":{{"content":"hi"}}}}"#).unwrap();
        writeln!(
            f,
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"first"}}]}}}}"#
        )
        .unwrap();
        writeln!(f, r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"Bash","input":{{"command":"gh issue create"}}}}]}}}}"#).unwrap();
        writeln!(f, r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Closes #4 merged"}}]}}}}"#).unwrap();
        let s = p.to_string_lossy().to_string();
        assert_eq!(
            last_assistant_message(&s, 1 << 20).as_deref(),
            Some("Closes #4 merged")
        );
        assert!(transcript_contains(
            &s,
            &["gh issue create".into()],
            1 << 20
        ));
        assert!(!transcript_contains(
            &s,
            &["attribution.yaml".into()],
            1 << 20
        ));
    }
}
