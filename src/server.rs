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
        .route("/actions", get(actions::<I>))
        .with_state(app)
}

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
        }
    };
    let ev = AgentEvent::from_envelope(&env, Utc::now());
    app.watcher.ingest(ev).await;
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
    let written = if req.force {
        app.watcher
            .iterm
            .write_text(&p.id, &req.text, true)
            .await
            .map_err(internal)?;
        let _ = app
            .watcher
            .store
            .event("write_forced", Some(&p.id), &req.text);
        true
    } else {
        app.watcher
            .safe_write(&p.id, &req.text)
            .await
            .map_err(internal)?
    };
    Ok(Json(
        serde_json::json!({ "pane": p.id, "name": p.name, "written": written }),
    ))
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
    let written = app
        .watcher
        .safe_write(&p.id, &prompt)
        .await
        .map_err(internal)?;
    let _ = app.watcher.store.log_invariant(
        &req.prompt,
        Some(&p.id),
        if written { "nudged_manual" } else { "refused" },
        "",
    );
    if written {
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
        serde_json::json!({ "pane": p.id, "written": written }),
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
}

async fn notify<I: Iterm + Clone + 'static>(
    State(app): State<App<I>>,
    Json(req): Json<NotifyReq>,
) -> Result<Json<serde_json::Value>, Err> {
    let ch = app
        .contact
        .send_now(&req.subject, &req.body)
        .await
        .map_err(internal)?;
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
    let path = {
        let book = app.watcher.sessions.read().await;
        let by_id = book
            .map
            .get(&q.session)
            .and_then(|r| r.transcript_path.clone());
        match by_id {
            Some(p) => Some(p),
            None => {
                let panes = app.watcher.panes().await;
                resolve_pane(&panes, &q.session).and_then(|p| {
                    p.transcript_path
                        .clone()
                        .or_else(|| book.by_pane(&p.id).and_then(|r| r.transcript_path.clone()))
                })
            }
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
    let book = app.watcher.sessions.read().await;
    if let Some(r) = book.map.get(&id) {
        return Ok(Json(r.clone()));
    }
    let panes = app.watcher.panes().await;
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
