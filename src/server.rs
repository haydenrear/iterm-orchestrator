//! Loopback HTTP API. Agent hooks post here; the `iterm-orchestrator` CLI talks to it.

use anyhow::Result;
use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Json},
    routing::{get, post},
    Router,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::brain::{context_pack, Brain};
use crate::config::Config;
use crate::contact::Contact;
use crate::hooks::{AgentEvent, HookEnvelope};
use crate::invariants::describe_panes;
use crate::iterm::Iterm;
use crate::session::ActionStatus;
use crate::snapshot::PaneHistory;
use crate::watcher::Watcher;

#[derive(Clone)]
pub struct App<I: Iterm + Clone + 'static> {
    pub cfg: Arc<Config>,
    pub watcher: Watcher<I>,
    pub brain: Brain,
    pub contact: Contact,
}

type Err = (StatusCode, String);

fn bad<E: std::fmt::Display>(e: E) -> Err {
    (StatusCode::BAD_REQUEST, e.to_string())
}
fn internal<E: std::fmt::Display>(e: E) -> Err {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

fn check_token(cfg: &Config, headers: &HeaderMap) -> Result<(), Err> {
    let ok = headers
        .get("x-iterm-orchestrator-token")
        .or_else(|| headers.get("x-orca-agent-hook-token"))
        .and_then(|v| v.to_str().ok())
        .map(|t| t == cfg.server.token)
        .unwrap_or(false);
    if ok {
        Ok(())
    } else {
        Err((StatusCode::UNAUTHORIZED, "bad token".into()))
    }
}

pub fn resolve_pane<'a>(panes: &'a [PaneHistory], needle: &str) -> Option<&'a PaneHistory> {
    let n = needle.trim();
    if n.is_empty() {
        return None;
    }
    let up = crate::hooks::normalize_pane_id(n);
    panes
        .iter()
        .find(|p| p.id == up)
        .or_else(|| panes.iter().find(|p| p.id.starts_with(&up)))
        .or_else(|| {
            n.parse::<usize>()
                .ok()
                .and_then(|i| panes.get(i.checked_sub(1)?))
        })
        .or_else(|| {
            panes
                .iter()
                .find(|p| p.name.to_lowercase().contains(&n.to_lowercase()))
        })
}

#[derive(Serialize)]
pub struct StatusResponse {
    pub now: chrono::DateTime<Utc>,
    pub panes: Vec<PaneHistory>,
    pub findings: Vec<String>,
    pub reminders: Vec<crate::state::Reminder>,
    pub recent: Vec<crate::state::EventRow>,
}

#[derive(Deserialize)]
pub struct AskReq {
    pub question: String,
    #[serde(default)]
    pub lines: Option<usize>,
}
#[derive(Deserialize)]
pub struct SendReq {
    pub pane: String,
    pub text: String,
    #[serde(default)]
    pub force: bool,
}
#[derive(Deserialize)]
pub struct NudgeReq {
    pub pane: String,
    /// Prompt name under ~/.iterm-orchestrator/prompts/ (also accepts the old `invariant` field).
    #[serde(alias = "invariant")]
    pub prompt: String,
}
#[derive(Deserialize)]
pub struct RemindReq {
    pub text: String,
    #[serde(default)]
    pub due_in_secs: Option<u64>,
    #[serde(default)]
    pub condition: Option<String>,
}
#[derive(Deserialize)]
pub struct RecoverReq {
    pub target: String,
    #[serde(default)]
    pub yes: bool,
}
#[derive(Deserialize)]
pub struct PaneReq {
    pub pane: String,
}
#[derive(Deserialize)]
pub struct Limit {
    #[serde(default = "default_limit")]
    pub limit: usize,
}
fn default_limit() -> usize {
    50
}

pub fn router<I: Iterm + Clone + 'static>(app: App<I>) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/hook/:provider", post(hook::<I>))
        .route("/status", get(status::<I>))
        .route("/panes", get(panes::<I>))
        .route("/events", get(events::<I>))
        .route("/ask", post(ask::<I>))
        .route("/send", post(send::<I>))
        .route("/nudge", post(nudge::<I>))
        .route("/close", post(close::<I>))
        .route("/remind", post(remind::<I>))
        .route("/reminders", get(reminders::<I>))
        .route("/reminders/:id", axum::routing::delete(forget::<I>))
        .route("/recover", post(recover::<I>))
        .route("/notify", post(notify::<I>))
        .route("/screen/:pane", get(screen::<I>))
        .route("/transcript", get(transcript::<I>))
        .route("/sessions", get(sessions::<I>))
        .route("/sessions/:id", get(session::<I>))
        .route("/sessions/:id/action", post(session_action::<I>))
        .route("/memory", get(memory_get::<I>).post(memory_put::<I>))
        .route("/prompts/:name", get(prompt::<I>))
        .route("/actions", get(actions::<I>).post(register_action::<I>))
        .route("/agenda", get(agenda::<I>))
        .route("/projects", get(projects::<I>))
        .route("/project", get(project::<I>))
        .route("/projects/register", post(register_project::<I>))
        .route("/project/reviewed", post(project_reviewed::<I>))
        .route("/project/transcripts", get(project_transcripts::<I>))
        .route("/project/search", get(project_search::<I>))
        .route("/project/prs", get(project_prs::<I>))
        .route("/project/pr", get(project_pr::<I>))
        .route("/project/issues", get(project_issues::<I>))
        .route("/project/issue", post(project_issue::<I>))
        .route("/sessions/:id/decision", post(session_decision::<I>))
        .route("/sessions/:id/reopen", post(session_reopen::<I>))
        .route("/sessions/:id/query", post(session_query::<I>))
        .route("/sessions/:id/harvest", post(session_harvest::<I>))
        .route("/spawn", post(spawn::<I>))
        .route("/report", post(report::<I>))
        .route("/self-improvement/commit", post(si_commit::<I>))
        .route("/schedules/:name/run", post(run_schedule::<I>))
        .route("/disk", get(disk::<I>))
        .route("/agent/live", get(agent_live::<I>))
        .route("/agent/attach", post(agent_attach::<I>))
        .with_state(app)
}

/// The longest `POST /hook` waits for its event to be ingested before replying anyway.
const HOOK_REPLY_WAIT: std::time::Duration = std::time::Duration::from_millis(100);

async fn hook<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(provider): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<&'static str, Err> {
    check_token(&app.cfg, &headers)?;
    let ct = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let env = if ct.contains("json") {
        let mut e: HookEnvelope = serde_json::from_str(&body).map_err(bad)?;
        if e.provider.is_empty() {
            e.provider = provider;
        }
        e
    } else {
        // Orca-style form: paneKey=<id>&payload=<json>
        let form: std::collections::HashMap<String, String> =
            serde_urlencoded::from_str(&body).map_err(bad)?;
        let payload = form
            .get("payload")
            .and_then(|p| serde_json::from_str(p).ok())
            .unwrap_or(serde_json::Value::Null);
        HookEnvelope {
            provider,
            pane: form
                .get("pane")
                .or_else(|| form.get("paneKey"))
                .cloned()
                .unwrap_or_default(),
            payload,
            agent: None,
        }
    };
    if let serde_json::Value::String(text) = &env.payload {
        // The relay sends what it read when it was not JSON: cut off at its stdin deadline, or
        // not a hook payload at all.
        tracing::warn!(
            provider = %env.provider,
            bytes = text.len(),
            "hook payload is not JSON (relay stdin deadline?)"
        );
    }
    let ev = AgentEvent::from_envelope(&env, Utc::now());
    // Ingest in order behind the registry lock, off this request (issue #20). Wait briefly so a
    // caller usually reads its own hook back, but never for a poll: the relay gives up at 300ms.
    let ingested = app.watcher.ingest_later(ev);
    let _ = tokio::time::timeout(HOOK_REPLY_WAIT, ingested).await;
    Ok("ok")
}

async fn status<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
) -> Result<Json<StatusResponse>, Err> {
    let panes = app.watcher.panes().await;
    let findings = describe_panes(&panes);
    Ok(Json(StatusResponse {
        now: Utc::now(),
        findings,
        reminders: app.watcher.store.pending_reminders().map_err(internal)?,
        recent: app.watcher.store.recent_events(15).map_err(internal)?,
        panes,
    }))
}

async fn panes<I: Iterm + Clone + 'static>(State(app): State<App<I>>) -> Json<Vec<PaneHistory>> {
    Json(app.watcher.panes().await)
}

async fn events<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<Limit>,
) -> Result<Json<Vec<crate::state::EventRow>>, Err> {
    Ok(Json(
        app.watcher.store.recent_events(q.limit).map_err(internal)?,
    ))
}

async fn ask<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<AskReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let panes = app.watcher.panes().await;
    let mut findings = describe_panes(&panes);
    {
        let book = app.watcher.sessions.read().await;
        for r in book.sorted() {
            let pending = r.pending_actions();
            if !pending.is_empty() {
                findings.push(format!(
                    "{}: pending actions {}",
                    r.name,
                    pending.join(", ")
                ));
            }
        }
    }
    let ctx = context_pack(
        &panes,
        req.lines.unwrap_or(app.cfg.watcher.tail_lines),
        &findings,
    );
    let prompt = format!("{ctx}\n# Question\n{}\n", req.question);
    let answer = app.brain.think(&prompt).await.map_err(internal)?;
    let _ = app.watcher.store.event("ask", None, &req.question);
    Ok(Json(serde_json::json!({ "answer": answer })))
}

async fn send<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<SendReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let panes = app.watcher.panes().await;
    let p = resolve_pane(&panes, &req.pane)
        .ok_or_else(|| bad(format!("no pane matches {:?}", req.pane)))?;
    let w = app
        .watcher
        .write_submit(&p.id, &req.text, req.force)
        .await
        .map_err(internal)?;
    Ok(Json(serde_json::json!({
        "pane": p.id,
        "name": p.name,
        "written": w.written,
        "submitted": w.submitted,
    })))
}

async fn nudge<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<NudgeReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let prompts = crate::config::Config::load_prompts().map_err(internal)?;
    let prompt = prompts
        .get(&req.prompt)
        .ok_or_else(|| {
            bad(format!(
                "no prompt named {:?} in ~/.iterm-orchestrator/prompts",
                req.prompt
            ))
        })?
        .trim()
        .to_string();
    let panes = app.watcher.panes().await;
    let p = resolve_pane(&panes, &req.pane)
        .ok_or_else(|| bad(format!("no pane matches {:?}", req.pane)))?;
    let w = app
        .watcher
        .safe_write(&p.id, &prompt)
        .await
        .map_err(internal)?;
    let written = w.written;
    // Typed but still on the input line: not done, so the action keeps its status.
    let outcome = match (written, w.submitted) {
        (false, _) => "refused",
        (true, Some(false)) => "nudged_unsubmitted",
        (true, _) => "nudged_manual",
    };
    let _ = app
        .watcher
        .store
        .log_invariant(&req.prompt, Some(&p.id), outcome, "");
    if outcome == "nudged_manual" {
        let mut book = app.watcher.sessions.write().await;
        if let Some(r) = book.by_pane_mut(&p.id) {
            r.set_action(
                &req.prompt,
                ActionStatus::Nudged,
                "nudged by hand",
                Utc::now(),
            );
            let id = r.id.clone();
            let _ = book.save(&id);
        }
    }
    Ok(Json(
        serde_json::json!({ "pane": p.id, "written": written, "submitted": w.submitted }),
    ))
}

async fn close<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<PaneReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let panes = app.watcher.panes().await;
    let p = resolve_pane(&panes, &req.pane)
        .ok_or_else(|| bad(format!("no pane matches {:?}", req.pane)))?;
    let _ = app
        .watcher
        .store
        .close_pane(&p.id, p.last_assistant_message.as_deref());
    app.watcher
        .iterm
        .close_session(&p.id)
        .await
        .map_err(internal)?;
    let _ = app
        .watcher
        .store
        .event("closed_by_user", Some(&p.id), &p.name);
    Ok(Json(serde_json::json!({ "closed": p.id, "name": p.name })))
}

async fn remind<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<RemindReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let due = req
        .due_in_secs
        .map(|s| Utc::now() + chrono::Duration::seconds(s as i64));
    if due.is_none() && req.condition.is_none() {
        return Err(bad(
            "a reminder needs --in <duration> or --when <condition>",
        ));
    }
    let id = app
        .watcher
        .store
        .add_reminder(&req.text, due, req.condition.as_deref())
        .map_err(internal)?;
    Ok(Json(
        serde_json::json!({ "id": id, "due_at": due, "condition": req.condition }),
    ))
}

async fn reminders<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
) -> Result<Json<Vec<crate::state::Reminder>>, Err> {
    Ok(Json(
        app.watcher.store.pending_reminders().map_err(internal)?,
    ))
}

async fn forget<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>, Err> {
    Ok(Json(
        serde_json::json!({ "deleted": app.watcher.store.delete_reminder(id).map_err(internal)? }),
    ))
}

async fn recover<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<RecoverReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let panes = app.watcher.panes().await;
    match req.target.as_str() {
        "docker" => {
            crate::recovery::restart_docker(app.cfg.docker.timeout_secs)
                .await
                .map_err(internal)?;
            Ok(Json(serde_json::json!({ "docker": "restarted" })))
        }
        "iterm" => {
            if !req.yes {
                return Err(bad("restarting iTerm2 closes every pane; pass --yes"));
            }
            let report =
                crate::recovery::restart_iterm(&app.watcher.iterm, &app.watcher.store, &panes)
                    .await
                    .map_err(internal)?;
            note_restarts(&app.watcher, &panes, "iterm", &report).await;
            Ok(Json(
                serde_json::json!({ "iterm": "restarted", "relaunch": report }),
            ))
        }
        "mac" => {
            if !req.yes {
                return Err(bad("restarting the Mac needs --yes"));
            }
            crate::recovery::restart_mac(&app.watcher.store, &panes)
                .await
                .map_err(internal)?;
            Ok(Json(
                serde_json::json!({ "mac": "restarting", "saved_sessions": panes.len() }),
            ))
        }
        other => Err(bad(format!(
            "unknown recovery target {other} (docker|iterm|mac)"
        ))),
    }
}

/// Record a restart on every session that had a pane in the relaunch plan.
pub async fn note_restarts<I: Iterm + Clone + 'static>(
    watcher: &Watcher<I>,
    panes: &[PaneHistory],
    target: &str,
    report: &[String],
) {
    let mut book = watcher.sessions.write().await;
    let now = Utc::now();
    for p in panes.iter().filter(|p| p.provider.is_agent()) {
        let key = p
            .agent_session_id
            .clone()
            .unwrap_or_else(|| crate::session::pane_key(&p.id));
        if let Some(r) = book.map.get_mut(&key) {
            let line = report
                .iter()
                .find(|l| l.contains(&p.name))
                .cloned()
                .unwrap_or_default();
            r.note_restart(target, &line, now);
            let _ = book.save(&key);
        }
    }
}

#[derive(Deserialize)]
pub struct NotifyReq {
    pub subject: String,
    pub body: String,
    /// Override the configured channels for this message.
    #[serde(default)]
    pub channels: Vec<String>,
}

async fn notify<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<NotifyReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let ch = if req.channels.is_empty() {
        app.contact.send_now(&req.subject, &req.body).await
    } else {
        app.contact
            .send_via(&req.channels, &req.subject, &req.body)
            .await
    }
    .map_err(internal)?;
    Ok(Json(serde_json::json!({ "channel": ch })))
}

/// The daily rundown: `contact.report_channels` (mail first by default).
async fn report<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<NotifyReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let ch = app
        .contact
        .send_via(&app.cfg.contact.report_channels, &req.subject, &req.body)
        .await
        .map_err(internal)?;
    let _ = app.watcher.store.event("report", None, &req.subject);
    Ok(Json(serde_json::json!({ "channel": ch })))
}

#[derive(Deserialize)]
pub struct Lines {
    #[serde(default = "default_lines")]
    pub lines: usize,
}
fn default_lines() -> usize {
    60
}

async fn screen<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(pane): Path<String>,
    Query(q): Query<Lines>,
) -> Result<Json<serde_json::Value>, Err> {
    let panes = app.watcher.panes().await;
    let p = resolve_pane(&panes, &pane).ok_or_else(|| bad(format!("no pane matches {pane:?}")))?;
    let live = app
        .watcher
        .iterm
        .contents(&p.id)
        .await
        .unwrap_or_else(|_| p.screen.clone());
    Ok(Json(
        serde_json::json!({ "pane": p.id, "name": p.name, "state": p.state.as_str(), "screen": crate::snapshot::tail_lines(&live, q.lines) }),
    ))
}

#[derive(Deserialize)]
pub struct TranscriptQ {
    pub session: String,
    #[serde(default = "default_turns")]
    pub turns: usize,
}
fn default_turns() -> usize {
    20
}

async fn transcript<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<TranscriptQ>,
) -> Result<Json<serde_json::Value>, Err> {
    // Panes before sessions: the poller holds the registry while it takes the session book.
    let panes = app.watcher.panes().await;
    let path = {
        let book = app.watcher.sessions.read().await;
        let by_id = book
            .map
            .get(&q.session)
            .and_then(|r| r.transcript_path.clone());
        match by_id {
            Some(p) => Some(p),
            None => resolve_pane(&panes, &q.session).and_then(|p| {
                p.transcript_path
                    .clone()
                    .or_else(|| book.by_pane(&p.id).and_then(|r| r.transcript_path.clone()))
            }),
        }
    };
    let Some(path) = path else {
        return Err(bad(format!("no transcript known for {:?}", q.session)));
    };
    let turns = crate::hooks::transcript_turns(&path, q.turns, 4 << 20);
    Ok(Json(
        serde_json::json!({ "transcript_path": path, "turns": turns.into_iter().map(|(r, t)| serde_json::json!({ "role": r, "text": t })).collect::<Vec<_>>() }),
    ))
}

#[derive(Deserialize)]
pub struct SessionsQ {
    #[serde(default)]
    pub state: String,
}

async fn sessions<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<SessionsQ>,
) -> Json<Vec<crate::session::SessionRecord>> {
    let book = app.watcher.sessions.read().await;
    Json(
        book.sorted()
            .into_iter()
            .filter(|r| q.state.is_empty() || r.state.as_str() == q.state)
            .cloned()
            .collect(),
    )
}

async fn session<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(id): Path<String>,
) -> Result<Json<crate::session::SessionRecord>, Err> {
    let panes = app.watcher.panes().await;
    let book = app.watcher.sessions.read().await;
    if let Some(r) = book.map.get(&id) {
        return Ok(Json(r.clone()));
    }
    let r = book
        .map
        .values()
        .find(|r| r.id.starts_with(&id))
        .or_else(|| resolve_pane(&panes, &id).and_then(|p| book.by_pane(&p.id)));
    r.cloned()
        .map(Json)
        .ok_or_else(|| bad(format!("no session matches {id:?}")))
}

#[derive(Deserialize)]
pub struct ActionReq {
    pub action: String,
    pub status: String,
    #[serde(default)]
    pub detail: String,
}

async fn session_action<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(id): Path<String>,
    Json(req): Json<ActionReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let status = ActionStatus::parse(&req.status)
        .ok_or_else(|| bad(format!("bad status {:?}", req.status)))?;
    let mut book = app.watcher.sessions.write().await;
    let key = book
        .map
        .keys()
        .find(|k| **k == id || k.starts_with(&id))
        .cloned()
        .ok_or_else(|| bad(format!("no session matches {id:?}")))?;
    let r = book.map.get_mut(&key).unwrap();
    r.set_action(&req.action, status, &req.detail, Utc::now());
    let state = r.state.as_str();
    book.save(&key).map_err(internal)?;
    let _ = app
        .watcher
        .store
        .log_invariant(&req.action, Some(&key), &req.status, &req.detail);
    Ok(Json(
        serde_json::json!({ "session": key, "action": req.action, "status": req.status, "state": state }),
    ))
}

async fn memory_get<I: Iterm + Clone + 'static>(
    State(_app): State<App<I>>,
) -> Json<serde_json::Value> {
    let text = std::fs::read_to_string(crate::config::Config::memory_path()).unwrap_or_default();
    Json(serde_json::json!({ "path": crate::config::Config::memory_path(), "content": text }))
}

#[derive(Deserialize)]
pub struct MemoryReq {
    pub content: String,
    #[serde(default)]
    pub replace: bool,
}

async fn memory_put<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<MemoryReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let path = crate::config::Config::memory_path();
    if req.replace {
        std::fs::write(&path, &req.content).map_err(internal)?;
    } else {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(internal)?;
        writeln!(
            f,
            "\n- {} — {}",
            Utc::now().format("%Y-%m-%d %H:%M"),
            req.content
                .trim()
                .trim_start_matches(['-', '*', ' '])
                .trim()
        )
        .map_err(internal)?;
    }
    let _ = app.watcher.store.event("memory", None, &req.content);
    Ok(Json(
        serde_json::json!({ "ok": true, "bytes": std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) }),
    ))
}

async fn prompt<I: Iterm + Clone + 'static>(
    State(_app): State<App<I>>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, Err> {
    let prompts = crate::config::Config::load_prompts().map_err(internal)?;
    let text = prompts
        .get(&name)
        .ok_or_else(|| bad(format!("no prompt {name:?}")))?;
    Ok(Json(serde_json::json!({ "name": name, "text": text })))
}

async fn actions<I: Iterm + Clone + 'static>(
    State(_app): State<App<I>>,
) -> Json<Vec<crate::config::ActionSpec>> {
    Json(crate::config::Config::load_actions())
}

// ---- agenda, projects, closure, harvest, spawn ---------------------------------------------

async fn agenda<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
) -> Json<Vec<crate::agenda::AgendaItem>> {
    let projects = app.watcher.projects.read().await;
    let sessions = app.watcher.sessions.read().await;
    Json(crate::agenda::compute(&sessions, &projects, Utc::now()))
}

/// A project summary with its sessions counted by state.
fn project_summary(
    p: &crate::project::ProjectRecord,
    sessions: &crate::session::Sessions,
) -> serde_json::Value {
    let mut by_state = std::collections::BTreeMap::<&str, usize>::new();
    for r in sessions
        .map
        .values()
        .filter(|r| r.project.as_deref() == Some(p.key.as_str()))
    {
        *by_state.entry(r.state.as_str()).or_default() += 1;
    }
    serde_json::json!({
        "key": p.key, "name": p.name, "registered": p.registered,
        "github": p.github, "roots": p.roots, "worktrees": p.worktrees.keys().collect::<Vec<_>>(),
        "sessions": by_state, "last_seen": p.last_seen,
        "last_review_at": p.self_improvement.last_review_at,
        "harvest_pending": p.self_improvement.pending, "issues_opened": p.issues.len(),
        "agent_prs": p.agent_prs.len(), "wiki_dir": format!("self-improvement/projects/{}", p.si_dir()),
    })
}

async fn projects<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
) -> Json<Vec<serde_json::Value>> {
    let book = app.watcher.projects.read().await;
    let sessions = app.watcher.sessions.read().await;
    Json(
        book.sorted()
            .into_iter()
            .map(|p| project_summary(p, &sessions))
            .collect(),
    )
}

#[derive(Deserialize)]
pub struct KeyQ {
    pub key: String,
    #[serde(default)]
    pub since: Option<String>,
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub number: Option<u64>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

async fn resolve_project<I: Iterm + Clone + 'static>(
    app: &App<I>,
    needle: &str,
) -> Result<crate::project::ProjectRecord, Err> {
    let book = app.watcher.projects.read().await;
    book.resolve(needle)
        .and_then(|k| book.map.get(&k).cloned())
        .ok_or_else(|| bad(format!("no project matches {needle:?} (list_projects)")))
}

fn slug_of(p: &crate::project::ProjectRecord) -> Result<String, Err> {
    p.github
        .as_ref()
        .map(|g| g.slug())
        .ok_or_else(|| bad(format!("{} has no GitHub remote", p.name)))
}

async fn project<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<KeyQ>,
) -> Result<Json<serde_json::Value>, Err> {
    let p = resolve_project(&app, &q.key).await?;
    let sessions = app.watcher.sessions.read().await;
    let ss: Vec<serde_json::Value> = sessions
        .sorted()
        .into_iter()
        .filter(|r| r.project.as_deref() == Some(p.key.as_str()))
        .map(|r| serde_json::json!({ "id": r.id, "name": r.name, "state": r.state.as_str(), "worktree": r.worktree, "branch": r.branch, "last_seen": r.last_seen, "closure": r.closure, "harvested": r.harvest.is_some() }))
        .collect();
    Ok(Json(serde_json::json!({ "project": p, "sessions": ss })))
}

#[derive(Deserialize)]
pub struct RegisterReq {
    /// A path inside the repository, or an existing project reference.
    pub project: String,
    #[serde(default = "yes")]
    pub registered: bool,
}
fn yes() -> bool {
    true
}

async fn register_project<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<RegisterReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let path = crate::project::expand_tilde(req.project.trim());
    let key = if std::path::Path::new(&path).is_dir() {
        crate::project::resolve_dir(&app.watcher.projects, &path)
            .await
            .map(|(k, _)| k)
            .ok_or_else(|| bad(format!("{path} is not inside a git repository")))?
    } else {
        resolve_project(&app, &req.project).await?.key
    };
    let mut book = app.watcher.projects.write().await;
    let r = book
        .map
        .get_mut(&key)
        .ok_or_else(|| bad("project vanished"))?;
    r.registered = req.registered;
    let wiki = if r.registered {
        crate::selfimprove::ensure_project(&crate::config::Config::self_improvement_dir(), r).ok()
    } else {
        None
    };
    let out = serde_json::json!({ "key": r.key, "name": r.name, "registered": r.registered, "roots": r.roots, "wiki": wiki });
    book.save(&key).map_err(internal)?;
    let _ = app.watcher.store.event(
        "project_registered",
        None,
        &format!("{key} {}", req.registered),
    );
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct ReviewedReq {
    pub key: String,
    #[serde(default)]
    pub note: String,
}

async fn project_reviewed<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<ReviewedReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let key = resolve_project(&app, &req.key).await?.key;
    let mut book = app.watcher.projects.write().await;
    let r = book
        .map
        .get_mut(&key)
        .ok_or_else(|| bad("project vanished"))?;
    r.self_improvement.last_review_at = Some(Utc::now());
    r.self_improvement.last_review_note = req.note;
    book.save(&key).map_err(internal)?;
    Ok(Json(serde_json::json!({ "key": key })))
}

fn parse_since(s: &Option<String>) -> Result<Option<chrono::DateTime<Utc>>, Err> {
    match s.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
        None => Ok(None),
        Some(x) => {
            if let Ok(d) = humantime::parse_duration(x) {
                return Ok(Some(
                    Utc::now() - chrono::Duration::from_std(d).map_err(bad)?,
                ));
            }
            chrono::DateTime::parse_from_rfc3339(x)
                .map(|t| Some(t.with_timezone(&Utc)))
                .or_else(|_| {
                    chrono::NaiveDate::parse_from_str(x, "%Y-%m-%d")
                        .map(|d| Some(d.and_hms_opt(0, 0, 0).unwrap().and_utc()))
                })
                .map_err(|_| bad(format!("bad since {x:?} (try 24h, 7d, 2026-10-01)")))
        }
    }
}

async fn project_transcripts<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<KeyQ>,
) -> Result<Json<serde_json::Value>, Err> {
    let p = resolve_project(&app, &q.key).await?;
    let since = parse_since(&q.since)?;
    let mut ts =
        tokio::task::spawn_blocking(move || crate::project::project_transcripts(&p, since))
            .await
            .map_err(internal)?;
    ts.truncate(q.limit);
    Ok(Json(serde_json::json!(ts)))
}

async fn project_search<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<KeyQ>,
) -> Result<Json<serde_json::Value>, Err> {
    let p = resolve_project(&app, &q.key).await?;
    let since = parse_since(&q.since)?;
    let (query, limit) = (q.q.clone(), q.limit);
    let hits = tokio::task::spawn_blocking(move || {
        let ts = crate::project::project_transcripts(&p, since);
        crate::project::search_transcripts(&ts, &query, limit)
    })
    .await
    .map_err(internal)?;
    Ok(Json(serde_json::json!(hits)))
}

async fn project_prs<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<KeyQ>,
) -> Result<Json<serde_json::Value>, Err> {
    let slug = slug_of(&resolve_project(&app, &q.key).await?)?;
    Ok(Json(
        crate::github::pr_list(&slug, q.state.as_deref().unwrap_or("open"))
            .await
            .map_err(internal)?,
    ))
}

async fn project_pr<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<KeyQ>,
) -> Result<Json<serde_json::Value>, Err> {
    let slug = slug_of(&resolve_project(&app, &q.key).await?)?;
    let n = q.number.ok_or_else(|| bad("number is required"))?;
    Ok(Json(
        crate::github::pr_view(&slug, n).await.map_err(internal)?,
    ))
}

async fn project_issues<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Query(q): Query<KeyQ>,
) -> Result<Json<serde_json::Value>, Err> {
    let slug = slug_of(&resolve_project(&app, &q.key).await?)?;
    Ok(Json(
        crate::github::issue_list(&slug, &q.q)
            .await
            .map_err(internal)?,
    ))
}

#[derive(Deserialize)]
pub struct IssueReq {
    pub project: String,
    pub title: String,
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub kind: String,
}

async fn project_issue<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<IssueReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let p = resolve_project(&app, &req.project).await?;
    let slug = slug_of(&p)?;
    let (url, created) = crate::github::issue_create(&slug, &req.title, &req.body, &req.labels)
        .await
        .map_err(internal)?;
    if created {
        let mut book = app.watcher.projects.write().await;
        if let Some(r) = book.map.get_mut(&p.key) {
            r.issues.push(crate::project::IssueRef {
                at: Utc::now(),
                url: url.clone(),
                title: req.title.clone(),
                kind: if req.kind.is_empty() {
                    "self-improvement".into()
                } else {
                    req.kind.clone()
                },
            });
            let _ = book.save(&p.key);
        }
        let _ = app.watcher.store.event("issue_opened", None, &url);
    }
    Ok(Json(
        serde_json::json!({ "url": url, "created": created, "existing": !created }),
    ))
}

/// Exact id, id prefix, or a pane reference.
async fn session_key<I: Iterm + Clone + 'static>(app: &App<I>, id: &str) -> Result<String, Err> {
    let panes = app.watcher.panes().await;
    let book = app.watcher.sessions.read().await;
    if book.map.contains_key(id) {
        return Ok(id.to_string());
    }
    if let Some(k) = book.map.keys().find(|k| k.starts_with(id)) {
        return Ok(k.clone());
    }
    resolve_pane(&panes, id)
        .and_then(|p| book.by_pane(&p.id))
        .map(|r| r.id.clone())
        .ok_or_else(|| bad(format!("no session matches {id:?}")))
}

#[derive(Deserialize)]
pub struct DecisionReq {
    /// `close` (= close_request: harvest findings first), `close_skip`, or `keep`.
    pub decision: String,
    #[serde(default)]
    pub note: String,
}

async fn session_decision<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(id): Path<String>,
    Json(req): Json<DecisionReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let d = crate::session::Decision::parse(&req.decision)
        .ok_or_else(|| bad("decision must be close, close_skip or keep"))?;
    let key = session_key(&app, &id).await?;
    let (project, state) = {
        let mut book = app.watcher.sessions.write().await;
        let r = book.map.get_mut(&key).unwrap();
        r.decide(d, &req.note, Utc::now());
        r.set_action(
            "closure",
            ActionStatus::Done,
            &format!("user decided {}", req.decision),
            Utc::now(),
        );
        let out = (r.project.clone(), r.state.as_str());
        book.save(&key).map_err(internal)?;
        out
    };
    if let Some(pk) = &project {
        let mut pb = app.watcher.projects.write().await;
        if let Some(p) = pb.map.get_mut(pk) {
            if d == crate::session::Decision::CloseRequest
                && !p.self_improvement.harvested.contains_key(&key)
            {
                p.self_improvement.pending.insert(key.clone());
            } else {
                p.self_improvement.pending.remove(&key);
            }
            let _ = pb.save(pk);
        }
    }
    let _ = app.watcher.store.event(
        "closure_decision",
        None,
        &format!("{key}: {}", req.decision),
    );
    Ok(Json(
        serde_json::json!({ "session": key, "decision": req.decision, "state": state }),
    ))
}

async fn session_reopen<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, Err> {
    let key = session_key(&app, &id).await?;
    let r = app
        .watcher
        .sessions
        .read()
        .await
        .map
        .get(&key)
        .cloned()
        .unwrap();
    if r.state.is_live()
        && r.pane_id
            .as_ref()
            .map(|p| futures_contains(&app, p))
            .unwrap_or(false)
    {
        return Err(bad(format!(
            "{key} is live in pane {}",
            r.pane_id.unwrap_or_default()
        )));
    }
    let entry = crate::state::RelaunchEntry {
        pane_id: r.pane_id.clone().unwrap_or_default(),
        name: r.name.clone(),
        provider: r.provider.clone(),
        cwd: r.worktree.clone().or(r.cwd.clone()),
        agent_session_id: (!key.starts_with("pane:")).then(|| key.clone()),
    };
    let cmd = crate::recovery::relaunch_command(&entry)
        .ok_or_else(|| bad(format!("cannot relaunch a {} session", r.provider)))?;
    let dir = entry.cwd.clone().unwrap_or_else(|| "~".into());
    let pane = app
        .watcher
        .iterm
        .open_tab(&dir, &cmd, Some(&r.name))
        .await
        .map_err(internal)?;
    {
        let mut book = app.watcher.sessions.write().await;
        if let Some(rec) = book.map.get_mut(&key) {
            let now = Utc::now();
            rec.pane_id = Some(crate::hooks::normalize_pane_id(&pane));
            rec.note_restart("reopen", &format!("{cmd} in {dir}"), now);
            rec.transition(
                crate::session::SessionState::Active,
                "reopened by the orchestrator",
                now,
            );
            rec.set_action("closure", ActionStatus::Done, "reopened", now);
            let _ = book.save(&key);
        }
    }
    let _ = app
        .watcher
        .store
        .event("session_reopened", Some(&pane), &format!("{key}: {cmd}"));
    Ok(Json(
        serde_json::json!({ "session": key, "pane": pane, "command": cmd, "cwd": dir }),
    ))
}

fn futures_contains<I: Iterm + Clone + 'static>(app: &App<I>, pane: &str) -> bool {
    app.watcher
        .registry
        .try_read()
        .map(|r| r.contains_key(pane))
        .unwrap_or(false)
}

#[derive(Deserialize)]
pub struct QueryReq {
    #[serde(default)]
    pub prompt: String,
    /// A prompt name from prompts/ instead of `prompt` (default `self_improvement_query`).
    #[serde(default)]
    pub prompt_name: String,
}

async fn session_query<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(id): Path<String>,
    Json(req): Json<QueryReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let key = session_key(&app, &id).await?;
    let r = app
        .watcher
        .sessions
        .read()
        .await
        .map
        .get(&key)
        .cloned()
        .unwrap();
    let prompt = if !req.prompt.trim().is_empty() {
        req.prompt
    } else {
        let name = if req.prompt_name.is_empty() {
            "self_improvement_query"
        } else {
            req.prompt_name.as_str()
        };
        crate::config::Config::load_prompts()
            .map_err(internal)?
            .get(name)
            .ok_or_else(|| bad(format!("no prompt {name:?}")))?
            .to_string()
    };
    let answer = crate::agent::query_session(&app.cfg, &r, &prompt)
        .await
        .map_err(internal)?;
    let _ = app.watcher.store.event(
        "session_query",
        r.pane_id.as_deref(),
        &format!("{key}\n{answer}"),
    );
    Ok(Json(
        serde_json::json!({ "session": key, "answer": answer }),
    ))
}

#[derive(Deserialize)]
pub struct HarvestReq {
    pub detail: String,
}

async fn session_harvest<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(id): Path<String>,
    Json(req): Json<HarvestReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let key = session_key(&app, &id).await?;
    let project = {
        let mut book = app.watcher.sessions.write().await;
        let r = book.map.get_mut(&key).unwrap();
        if let Some(h) = &r.harvest {
            return Err(bad(format!("{key} was already harvested at {}", h.at)));
        }
        r.harvest = Some(crate::session::Harvest {
            at: Utc::now(),
            detail: req.detail.clone(),
        });
        let p = r.project.clone();
        book.save(&key).map_err(internal)?;
        p
    };
    if let Some(pk) = &project {
        let mut pb = app.watcher.projects.write().await;
        if let Some(p) = pb.map.get_mut(pk) {
            p.self_improvement.pending.remove(&key);
            p.self_improvement.harvested.insert(key.clone(), Utc::now());
            let _ = pb.save(pk);
        }
    }
    let _ = app.watcher.store.event("harvest", None, &key);
    Ok(Json(
        serde_json::json!({ "session": key, "project": project }),
    ))
}

#[derive(Deserialize)]
pub struct SpawnReq {
    pub project: String,
    pub task: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub pr: Option<u64>,
    #[serde(default)]
    pub provider: String,
}

async fn spawn<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<SpawnReq>,
) -> Result<Json<serde_json::Value>, Err> {
    if !app.cfg.policy.spawn_agents {
        return Err(bad(
            "spawning agents is off (policy.spawn_agents = false); recommend instead",
        ));
    }
    let p = resolve_project(&app, &req.project).await?;
    let day = Utc::now() - chrono::Duration::hours(24);
    let today: usize = app
        .watcher
        .projects
        .read()
        .await
        .map
        .values()
        .map(|r| r.spawned.iter().filter(|s| s.at > day).count())
        .sum();
    if today >= app.cfg.policy.max_spawned_per_day {
        return Err(bad(format!(
            "daily cap reached ({today} of policy.max_spawned_per_day = {}); recommend instead",
            app.cfg.policy.max_spawned_per_day
        )));
    }
    let root = p
        .primary_root()
        .ok_or_else(|| bad("project has no root on this machine"))?
        .to_string();
    let branch = if req.branch.trim().is_empty() {
        format!("agent/{}", Utc::now().format("%Y%m%d-%H%M%S"))
    } else {
        req.branch.clone()
    };
    let wt = crate::project::add_worktree(&root, &branch, req.pr)
        .await
        .map_err(internal)?;
    let task = format!(
        "{}\n\nIf you open a pull request, label it `{}` (gh pr create --label {}; create the label if the repository lacks it).",
        req.task.trim(),
        crate::prs::LABEL,
        crate::prs::LABEL
    );
    let provider = if req.provider.is_empty() {
        "claude"
    } else {
        req.provider.as_str()
    };
    let cmd = match provider {
        "claude" => {
            let bin = crate::iterm::shell_quote(&crate::agent::claude_bin().to_string_lossy());
            match &app.cfg.agent.model {
                Some(m) => format!(
                    "{bin} --model {} {}",
                    crate::iterm::shell_quote(m),
                    crate::iterm::shell_quote(&task)
                ),
                None => format!("{bin} {}", crate::iterm::shell_quote(&task)),
            }
        }
        "codex" => format!("codex {}", crate::iterm::shell_quote(&task)),
        other => {
            return Err(bad(format!(
                "provider must be claude or codex, got {other}"
            )))
        }
    };
    let name = format!("agent: {}", wt.rsplit('/').next().unwrap_or(&branch));
    let pane = app
        .watcher
        .iterm
        .open_tab(&wt, &cmd, Some(&name))
        .await
        .map_err(internal)?;
    {
        let mut book = app.watcher.projects.write().await;
        if let Some(r) = book.map.get_mut(&p.key) {
            r.spawned.push(crate::project::SpawnRef {
                at: Utc::now(),
                worktree: wt.clone(),
                branch: branch.clone(),
                task: req.task.chars().take(400).collect(),
                pane_id: Some(pane.clone()),
            });
            let _ = book.save(&p.key);
        }
    }
    let _ = app
        .watcher
        .store
        .event("agent_spawned", Some(&pane), &format!("{} {wt}", p.key));
    Ok(Json(
        serde_json::json!({ "project": p.key, "worktree": wt, "branch": branch, "pane": pane }),
    ))
}

#[derive(Deserialize)]
pub struct RegisterActionReq {
    #[serde(flatten)]
    pub spec: crate::config::ActionSpec,
    /// The prompt text, saved as prompts/<spec.prompt or name>.md.
    #[serde(default)]
    pub prompt_text: String,
}

async fn register_action<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(mut req): Json<RegisterActionReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let name = req.spec.name.trim().to_string();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(bad("action name must be [A-Za-z0-9_-]+"));
    }
    const TRIGGERS: [&str; 5] = [
        "work_completed",
        "stop",
        "pane_idle",
        "session_inactive",
        "pane_closed",
    ];
    if !TRIGGERS.contains(&req.spec.on.as_str()) {
        return Err(bad(format!("on must be one of {TRIGGERS:?}")));
    }
    if !["agent", "agent_now", "nudge", "notify"].contains(&req.spec.mode.as_str()) {
        return Err(bad("mode must be agent, agent_now, nudge or notify"));
    }
    if req.spec.prompt.is_empty() {
        req.spec.prompt = name.clone();
    }
    use crate::config::Config;
    let prompt_path = Config::prompts_dir().join(format!("{}.md", req.spec.prompt));
    if !req.prompt_text.trim().is_empty() {
        std::fs::write(&prompt_path, req.prompt_text.trim().to_string() + "\n")
            .map_err(internal)?;
    } else if !prompt_path.exists()
        && Config::load_prompts()
            .map_err(internal)?
            .get(&req.spec.prompt)
            .is_none()
    {
        return Err(bad(format!(
            "prompt {} does not exist; pass prompt_text",
            req.spec.prompt
        )));
    }
    req.spec.name = name.clone();
    let path = Config::actions_dir().join(format!("{name}.toml"));
    std::fs::write(&path, toml::to_string_pretty(&req.spec).map_err(internal)?)
        .map_err(internal)?;
    let _ = app.watcher.store.event("action_registered", None, &name);
    Ok(Json(
        serde_json::json!({ "action": name, "path": path, "prompt": prompt_path }),
    ))
}

#[derive(Deserialize)]
pub struct CommitReq {
    pub message: String,
}

async fn si_commit<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<CommitReq>,
) -> Json<serde_json::Value> {
    let id = crate::selfimprove::commit(
        &crate::config::Config::self_improvement_dir(),
        &req.message,
        app.cfg.self_improvement.remote.as_deref(),
    );
    Json(serde_json::json!({ "commit": id }))
}

async fn disk<I: Iterm + Clone + 'static>(State(app): State<App<I>>) -> Json<serde_json::Value> {
    let projects: Vec<_> = app
        .watcher
        .projects
        .read()
        .await
        .map
        .values()
        .cloned()
        .collect();
    Json(crate::disk::report(&projects).await)
}

async fn agent_live<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
) -> Result<Json<serde_json::Value>, Err> {
    let live = crate::agent::live_session(&app.watcher.iterm)
        .await
        .map_err(internal)?;
    Ok(Json(serde_json::json!({ "live": live })))
}

/// Select the owned tab by id; create and register one if it closed.
async fn agent_attach<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
) -> Result<Json<serde_json::Value>, Err> {
    let live = crate::agent::attach_remote_tab(&app.cfg, &app.watcher.iterm)
        .await
        .map_err(internal)?;
    Ok(Json(
        serde_json::json!({ "pane": live.pane, "session": live.session_id }),
    ))
}

async fn run_schedule<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, Err> {
    let spec = app
        .cfg
        .schedules
        .iter()
        .find(|s| s.name == name)
        .cloned()
        .ok_or_else(|| bad(format!("no schedule {name:?}")))?;
    let _ = app.watcher.store.set_kv(
        &format!("schedule:{name}"),
        &chrono::Local::now().to_rfc3339(),
    );
    let (cfg, watcher) = (app.cfg.clone(), app.watcher.clone());
    tokio::spawn(async move { crate::schedule::run_schedule(&cfg, &watcher, &spec).await });
    Ok(Json(
        serde_json::json!({ "status": format!("started {name}; results in `iterm-orchestrator events`") }),
    ))
}

pub async fn serve<I: Iterm + Clone + 'static>(app: App<I>) -> Result<()> {
    let addr = format!("{}:{}", app.cfg.server.bind, app.cfg.server.port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("listening on http://{addr}");
    axum::serve(listener, router(app)).await?;
    Ok(())
}

impl IntoResponse for StatusResponse {
    fn into_response(self) -> axum::response::Response {
        Json(self).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iterm::Session;

    fn pane(id: &str, name: &str) -> PaneHistory {
        let s = Session {
            id: id.into(),
            window: 1,
            tab: 1,
            name: name.into(),
            tty: String::new(),
            processing: false,
            at_prompt: true,
        };
        PaneHistory::new(&s, Utc::now())
    }

    #[test]
    fn resolves_by_prefix_name_or_index() {
        let panes = vec![
            pane("AAAA-1", "Epic 462 (claude)"),
            pane("BBBB-2", "spec (codex)"),
        ];
        assert_eq!(resolve_pane(&panes, "aaaa").unwrap().id, "AAAA-1");
        assert_eq!(resolve_pane(&panes, "w0t4p0:aaaa-1").unwrap().id, "AAAA-1");
        assert_eq!(resolve_pane(&panes, "spec").unwrap().id, "BBBB-2");
        assert_eq!(resolve_pane(&panes, "2").unwrap().id, "BBBB-2");
        assert!(resolve_pane(&panes, "zzz").is_none());
    }
}
