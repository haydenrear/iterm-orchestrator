//! The watcher owns the pane registry. It polls iTerm2, folds hook events in, classifies every
//! pane, and emits `Signal`s the invariant engine and reminders react to.

use anyhow::Result;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};

use crate::config::Config;
use crate::hooks::{self, AgentEvent};
use crate::iterm::Iterm;
use crate::project::{GitInfo, Projects};
use crate::session::{pane_key, SessionState, Sessions};
use crate::snapshot::{detect_provider, Classifier, PaneHistory, PaneState};
use crate::state::Store;

#[derive(Debug, Clone)]
#[allow(dead_code)] // event payloads are for consumers; not every consumer reads every field
pub enum Signal {
    /// A pane appeared.
    PaneOpened(String),
    /// A pane went away (user closed it, or iTerm2 died).
    PaneClosed(String),
    /// State transition.
    StateChanged {
        pane_id: String,
        from: PaneState,
        to: PaneState,
    },
    /// An agent finished a turn (hook Stop). `turn_secs`: since the user's last prompt.
    TurnComplete {
        pane_id: String,
        turn_secs: Option<i64>,
    },
    /// A session lost its pane or its agent (pane closed, SessionEnd, missing after a restart).
    SessionInactive {
        session_id: String,
        pane_id: Option<String>,
        reason: String,
    },
    /// A completion pattern fired in a pane: a ticket/PR/epic closed.
    WorkCompleted { pane_id: String },
    /// The user typed a prompt in a pane.
    UserPrompt { pane_id: String },
    /// Docker daemon check changed.
    DockerHealth { ok: bool, consecutive_failures: u32 },
}

/// Whether a poll's classification is announced as a `StateChanged` signal.
pub fn should_announce(is_new: bool, before: PaneState, after: PaneState) -> bool {
    if is_new {
        matches!(
            after,
            PaneState::WaitingForUser | PaneState::Stalled | PaneState::LowEntropyLoop
        )
    } else {
        before != after
    }
}

pub type Registry = Arc<RwLock<HashMap<String, PaneHistory>>>;
pub type SessionBook = Arc<RwLock<Sessions>>;
pub type ProjectBook = Arc<RwLock<Projects>>;
/// cwd -> (when resolved, project key and git facts; None when not a git repository).
type CwdCache =
    Arc<std::sync::Mutex<HashMap<String, (std::time::Instant, Option<(String, GitInfo)>)>>>;

#[derive(Clone)]
pub struct Watcher<I: Iterm + Clone + 'static> {
    pub cfg: Arc<Config>,
    pub iterm: I,
    pub store: Store,
    /// Lock order when holding more than one: registry, then projects, then sessions. The poller
    /// holds the registry while it updates sessions, so never call `panes()` with a book held.
    pub registry: Registry,
    pub sessions: SessionBook,
    pub projects: ProjectBook,
    pub classifier: Arc<Classifier>,
    pub signals: broadcast::Sender<Signal>,
    cwd_cache: CwdCache,
    swept: Arc<std::sync::atomic::AtomicBool>,
    pub codex: Arc<std::sync::Mutex<crate::codex::Tracker>>,
    /// Sessions a tab left for another Codex thread, deactivated after the poll.
    superseded: Arc<std::sync::Mutex<Vec<String>>>,
}

impl<I: Iterm + Clone + 'static> Watcher<I> {
    pub fn new(cfg: Arc<Config>, iterm: I, store: Store) -> Result<Self> {
        let (tx, _) = broadcast::channel(256);
        let sessions = Sessions::load(&Config::sessions_dir())?;
        let projects = Projects::load(&Config::projects_dir())?;
        Ok(Self {
            classifier: Arc::new(Classifier::new(&cfg.watcher)),
            cfg,
            iterm,
            store,
            registry: Arc::new(RwLock::new(HashMap::new())),
            sessions: Arc::new(RwLock::new(sessions)),
            projects: Arc::new(RwLock::new(projects)),
            signals: tx,
            cwd_cache: Arc::new(std::sync::Mutex::new(HashMap::new())),
            swept: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            codex: Arc::new(std::sync::Mutex::new(crate::codex::Tracker::default())),
            superseded: Arc::new(std::sync::Mutex::new(Vec::new())),
        })
    }

    /// Link a session to the project its cwd belongs to. Git (and `gh`, once per new repository)
    /// runs off the hot path; results are cached per cwd for ten minutes.
    fn link_project(&self, session_id: &str, cwd: &str) {
        let cached = self
            .cwd_cache
            .lock()
            .ok()
            .and_then(|c| c.get(cwd).cloned())
            .filter(|(at, _)| at.elapsed() < std::time::Duration::from_secs(600));
        let me = self.clone();
        let (sid, cwd) = (session_id.to_string(), cwd.to_string());
        tokio::spawn(async move {
            let resolved = match cached {
                Some((_, r)) => r,
                None => {
                    let r = crate::project::resolve_dir(&me.projects, &cwd).await;
                    if let Ok(mut c) = me.cwd_cache.lock() {
                        c.insert(cwd.clone(), (std::time::Instant::now(), r.clone()));
                    }
                    r
                }
            };
            let Some((key, info)) = resolved else { return };
            let mut book = me.sessions.write().await;
            if let Some(r) = book.map.get_mut(&sid) {
                if r.cwd.as_deref() != Some(cwd.as_str()) {
                    return; // moved on since
                }
                let wt = info.is_linked_worktree().then(|| info.toplevel.clone());
                if r.project.as_deref() == Some(key.as_str())
                    && r.worktree == wt
                    && r.branch == info.branch
                {
                    return;
                }
                r.project = Some(key.clone());
                r.worktree = wt;
                r.branch = info.branch.clone();
                let _ = book.save(&sid);
                let _ = me
                    .store
                    .event("session_project", None, &format!("{sid} -> {key}"));
            }
        });
    }

    /// Mark a session inactive and announce it. Only a closure decision closes a session.
    pub async fn deactivate(&self, session_id: &str, reason: &str) {
        let pane = {
            let mut book = self.sessions.write().await;
            let Some(r) = book.map.get_mut(session_id) else {
                return;
            };
            if !r.deactivate(reason, Utc::now()) {
                return;
            }
            let pane = r.pane_id.clone();
            let _ = book.save(session_id);
            pane
        };
        let _ = self.store.event(
            "session_inactive",
            pane.as_deref(),
            &format!("{session_id}: {reason}"),
        );
        self.emit(Signal::SessionInactive {
            session_id: session_id.into(),
            pane_id: pane,
            reason: reason.into(),
        });
    }

    /// After the first poll: sessions that were live before the daemon started but have no pane
    /// now did not come back after a restart (or a crash).
    async fn sweep_missing(&self) {
        if self.swept.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let live: std::collections::HashSet<String> =
            self.registry.read().await.keys().cloned().collect();
        let missing: Vec<String> = self
            .sessions
            .read()
            .await
            .map
            .values()
            .filter(|r| r.state.is_live())
            .filter(|r| {
                r.pane_id
                    .as_ref()
                    .map(|p| !live.contains(p))
                    .unwrap_or(true)
            })
            .map(|r| r.id.clone())
            .collect();
        for id in missing {
            self.deactivate(
                &id,
                "not reopened after restart (no pane when the daemon started)",
            )
            .await;
        }
    }

    /// Update the session record behind a pane. `f` returns a reason string when it changed something.
    async fn with_session<F: FnOnce(&mut crate::session::SessionRecord, chrono::DateTime<Utc>)>(
        &self,
        pane: &PaneHistory,
        f: F,
    ) {
        let now = Utc::now();
        let mut book = self.sessions.write().await;
        let key = match &pane.agent_session_id {
            Some(id) => book.bind(&pane.id, id, now),
            None => pane_key(&pane.id),
        };
        // A pane shows one session: older live records on it were left (a new Claude session in the
        // same tab, a Codex /resume of another thread).
        let left: Vec<String> = book
            .map
            .values()
            .filter(|r| {
                r.pane_id.as_deref() == Some(pane.id.as_str()) && r.id != key && r.state.is_live()
            })
            .filter(|_| pane.agent_session_id.is_some())
            .map(|r| r.id.clone())
            .collect();
        for old in &left {
            if let Some(r) = book.map.get_mut(old) {
                r.deactivate("its tab moved on to another session", now);
                let _ = book.save(old);
            }
            self.emit(Signal::SessionInactive {
                session_id: old.clone(),
                pane_id: Some(pane.id.clone()),
                reason: "its tab moved on to another session".into(),
            });
        }
        let r = book.get_or_create(
            &key,
            pane.provider.as_str(),
            Some(&pane.id),
            &pane.name,
            now,
        );
        r.name = pane.name.clone();
        r.last_seen = now;
        let mut relink = None;
        if let Some(c) = &pane.cwd {
            if r.cwd.as_deref() != Some(c.as_str()) || r.project.is_none() {
                relink = Some(c.clone());
            }
            r.cwd = Some(c.clone());
        }
        if pane.transcript_path.is_some() {
            r.transcript_path = pane.transcript_path.clone();
        }
        f(r, now);
        if let Err(e) = book.save(&key) {
            tracing::warn!("save session {key}: {e:#}");
        }
        drop(book);
        if let Some(cwd) = relink {
            self.link_project(&key, &cwd);
        }
    }

    pub fn emit(&self, s: Signal) {
        let _ = self.signals.send(s);
    }

    pub async fn panes(&self) -> Vec<PaneHistory> {
        let reg = self.registry.read().await;
        let mut v: Vec<PaneHistory> = reg.values().cloned().collect();
        v.sort_by_key(|p| (p.window, p.tab, p.id.clone()));
        v
    }

    /// One poll: list sessions, read screens, classify, diff against the registry.
    pub async fn poll_once(&self) -> Result<()> {
        let now = Utc::now();
        let sessions = self.iterm.list_sessions().await?;
        let mut reg = self.registry.write().await;

        let live: std::collections::HashSet<String> =
            sessions.iter().map(|s| s.id.clone()).collect();
        let gone: Vec<String> = reg.keys().filter(|k| !live.contains(*k)).cloned().collect();
        for id in gone {
            if let Ok(mut c) = self.codex.lock() {
                c.forget(&id);
            }
            if let Some(p) = reg.remove(&id) {
                let _ = self
                    .store
                    .close_pane(&id, p.last_assistant_message.as_deref());
                let _ = self.store.event("pane_closed", Some(&id), &p.name);
                let sid = self
                    .sessions
                    .read()
                    .await
                    .by_pane(&id)
                    .map(|r| r.id.clone());
                if let Some(sid) = sid {
                    self.deactivate(&sid, "pane closed").await;
                }
                self.emit(Signal::PaneClosed(id));
            }
        }

        let mut codex_events: Vec<AgentEvent> = Vec::new();
        for s in sessions {
            let is_new = !reg.contains_key(&s.id);
            let entry = reg
                .entry(s.id.clone())
                .or_insert_with(|| PaneHistory::new(&s, now));
            entry.name = s.name.clone();
            entry.tty = s.tty.clone();
            entry.window = s.window;
            entry.tab = s.tab;
            entry.processing = s.processing;
            entry.at_prompt = s.at_prompt;

            // Foreground process + cwd: cheap enough every poll for a handful of panes,
            // but cwd from hooks wins when present.
            let info = self.iterm.inspect(&s).await;
            entry.foreground = info.command.clone();
            if entry.cwd.is_none() || entry.last_hook_at.is_none() {
                if let Some(c) = info.cwd {
                    entry.cwd = Some(c);
                }
            }
            entry.provider = detect_provider(&s.name, &info.command);
            if entry.provider == crate::snapshot::Provider::Codex {
                if let Some(cwd) = entry.cwd.clone() {
                    codex_events.extend(self.codex_sync(
                        &s.id,
                        &cwd,
                        info.started,
                        s.processing,
                        now,
                    ));
                }
            }

            let screen = self.iterm.contents(&s.id).await.unwrap_or_default();
            let fresh = entry.observe(screen, self.classifier.low_entropy_threshold, now);
            if !fresh.is_empty()
                && self.classifier.is_completion(&fresh.join("\n"))
                && entry.completed_at.is_none()
            {
                entry.completed_at = Some(now);
                let _ = self
                    .store
                    .event("work_completed", Some(&s.id), "screen pattern");
                let snapshot = entry.clone();
                self.with_session(&snapshot, |r, now| {
                    r.transition(SessionState::Completed, "completion pattern on screen", now);
                })
                .await;
                self.emit(Signal::WorkCompleted {
                    pane_id: s.id.clone(),
                });
            }

            let before = entry.state;
            let after = self.classifier.classify(entry, now);
            entry.state = after;
            match after {
                PaneState::IdleAgent | PaneState::IdleShell => {
                    if entry.idle_since.is_none() {
                        entry.idle_since = Some(now);
                    }
                }
                _ => entry.idle_since = None,
            }
            if is_new {
                let _ = self.store.event("pane_opened", Some(&s.id), &s.name);
                self.emit(Signal::PaneOpened(s.id.clone()));
            }
            // A new pane has no real previous state; it still announces any state that needs the
            // user (waiting, stalled, looping), or a pane that was already waiting when iterm-orchestrator started
            // would never be reported.
            if should_announce(is_new, before, after) {
                let _ = self.store.event(
                    "state",
                    Some(&s.id),
                    &format!("{} -> {}", before.as_str(), after.as_str()),
                );
                self.emit(Signal::StateChanged {
                    pane_id: s.id.clone(),
                    from: before,
                    to: after,
                });
            }
            let _ = self.store.upsert_pane(entry);
            if entry.provider.is_agent() && (is_new || before != after) {
                let snapshot = entry.clone();
                self.with_session(&snapshot, |r, now| {
                    if snapshot.state == PaneState::Working && r.state != SessionState::Active {
                        r.transition(SessionState::Active, "pane working", now);
                    }
                })
                .await;
            }
        }
        drop(reg);
        for ev in codex_events {
            self.ingest(ev).await;
        }
        let gone: Vec<String> = self
            .superseded
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for sid in gone {
            self.deactivate(&sid, "its tab switched to another Codex thread")
                .await;
        }
        self.sweep_missing().await;
        Ok(())
    }

    /// Codex tabs have no trusted hooks by default: bind the tab to the thread Codex recorded and
    /// turn new rollout lines into the same events Claude Code's hooks deliver.
    fn codex_sync(
        &self,
        pane: &str,
        cwd: &str,
        started: Option<chrono::DateTime<Utc>>,
        working: bool,
        now: chrono::DateTime<Utc>,
    ) -> Vec<AgentEvent> {
        let Ok(mut tracker) = self.codex.lock() else {
            return vec![];
        };
        let prev = tracker.bindings.get(pane).map(|b| b.thread.id.clone());
        let Some((thread, events)) = tracker.sync(pane, cwd, started, working) else {
            return vec![];
        };
        if let Some(old) = prev.filter(|p| *p != thread.id) {
            if let Ok(mut q) = self.superseded.lock() {
                q.push(old);
            }
        }
        let ev = |event: &str, prompt: Option<String>, message: Option<String>| AgentEvent {
            at: now,
            provider: crate::snapshot::Provider::Codex,
            pane_id: pane.to_string(),
            event: event.into(),
            session_id: Some(thread.id.clone()),
            transcript_path: Some(thread.rollout_path.clone()),
            cwd: Some(thread.cwd.clone()),
            tool_name: None,
            prompt,
            message,
            synthetic: true,
        };
        match events {
            None => {
                let how = tracker.bindings.get(pane).map(|b| b.how).unwrap_or("?");
                let _ = self.store.event(
                    "codex_bound",
                    Some(pane),
                    &format!("{} ({how}) {}", thread.id, thread.title),
                );
                vec![ev("SessionStart", None, None)]
            }
            Some(evs) => evs
                .into_iter()
                .map(|e| match e {
                    crate::codex::RolloutEvent::Prompt(text) => ev("UserPromptSubmit", text, None),
                    crate::codex::RolloutEvent::TurnEnd(msg) => ev("Stop", None, msg),
                })
                .collect(),
        }
    }

    /// Fold a hook event into the pane it belongs to, and into its session record.
    pub async fn ingest(&self, ev: AgentEvent) {
        let mut reg = self.registry.write().await;
        let Some(p) = reg.get_mut(&ev.pane_id) else {
            tracing::debug!(pane = %ev.pane_id, event = %ev.event, "hook for unknown pane");
            let _ = self
                .store
                .event("hook_orphan", Some(&ev.pane_id), &ev.event);
            return;
        };
        p.last_hook_event = Some(ev.event.clone());
        p.last_hook_at = Some(ev.at);
        if ev.provider.is_agent() {
            p.provider = ev.provider;
        }
        if let Some(c) = &ev.cwd {
            p.cwd = Some(c.clone());
        }
        if let Some(s) = &ev.session_id {
            p.agent_session_id = Some(s.clone());
        }
        if let Some(t) = &ev.transcript_path {
            p.transcript_path = Some(t.clone());
        }
        if ev.provider == crate::snapshot::Provider::Codex && !ev.synthetic {
            if let (Some(sid), Some(t)) = (&ev.session_id, &ev.transcript_path) {
                let cwd = ev.cwd.clone().or(p.cwd.clone()).unwrap_or_default();
                let left = self
                    .codex
                    .lock()
                    .ok()
                    .and_then(|mut c| c.adopt(&ev.pane_id, sid, t, &cwd));
                if let (Some(old), Ok(mut q)) = (left, self.superseded.lock()) {
                    q.push(old);
                }
            }
        }
        let _ = self.store.event(
            &format!("hook:{}", ev.event),
            Some(&ev.pane_id),
            ev.tool_name.as_deref().unwrap_or(""),
        );
        let mut completed_now = false;
        let turn_secs = p.last_user_input.map(|t| (ev.at - t).num_seconds());
        if ev.is_user_prompt() {
            p.last_user_input = Some(ev.at);
            p.completed_at = None;
        } else if ev.is_stop() {
            if let Some(path) = &p.transcript_path {
                if let Some(m) = hooks::last_assistant_message(path, 2 << 20) {
                    if self.classifier.is_completion(&m) && p.completed_at.is_none() {
                        p.completed_at = Some(ev.at);
                        completed_now = true;
                        let _ = self
                            .store
                            .event("work_completed", Some(&ev.pane_id), "transcript");
                    }
                    p.last_assistant_message = Some(m);
                }
            } else if let Some(m) = &ev.message {
                p.last_assistant_message = Some(m.clone());
            }
        }
        let _ = self.store.upsert_pane(p);
        let snapshot = p.clone();
        drop(reg);

        let is_prompt = ev.is_user_prompt();
        let is_end = ev.event == "SessionEnd";
        let is_stop = ev.is_stop() && !is_end;
        let event_name = ev.event.clone();
        self.with_session(&snapshot, |r, now| {
            if is_prompt {
                r.note_prompt(now);
            } else if is_stop {
                r.note_stop(now, snapshot.last_assistant_message.clone());
                if completed_now {
                    r.transition(
                        SessionState::Completed,
                        "completion pattern in last message",
                        now,
                    );
                }
            } else if matches!(
                event_name.as_str(),
                "PostToolUse" | "PreToolUse" | "Notification" | "SessionStart"
            ) && r.state != SessionState::Active
            {
                r.transition(SessionState::Active, &event_name, now);
            }
        })
        .await;

        if is_prompt {
            self.emit(Signal::UserPrompt {
                pane_id: ev.pane_id.clone(),
            });
        }
        if completed_now {
            self.emit(Signal::WorkCompleted {
                pane_id: ev.pane_id.clone(),
            });
        }
        if is_stop {
            self.emit(Signal::TurnComplete {
                pane_id: ev.pane_id.clone(),
                turn_secs,
            });
        }
        if is_end {
            let sid = self
                .sessions
                .read()
                .await
                .by_pane(&ev.pane_id)
                .map(|r| r.id.clone());
            if let Some(sid) = sid {
                self.deactivate(&sid, "agent session ended").await;
            }
        }
    }

    /// Type into a pane only when the agent is idle and the user has not touched it recently.
    /// This is the "user takes precedence" rule; every write goes through here.
    pub async fn safe_write(&self, pane_id: &str, text: &str) -> Result<bool> {
        let now = Utc::now();
        let ok = {
            let reg = self.registry.read().await;
            let Some(p) = reg.get(pane_id) else {
                anyhow::bail!("unknown pane {pane_id}")
            };
            let quiet = !p.user_recently_active(self.cfg.policy.user_quiet_secs as i64, now);
            let idle = matches!(p.state, PaneState::IdleAgent | PaneState::IdleShell);
            quiet && idle && !p.processing
        };
        if !ok {
            let _ = self
                .store
                .event("write_refused", Some(pane_id), "pane busy or user active");
            return Ok(false);
        }
        self.iterm.write_text(pane_id, text, true).await?;
        let _ = self.store.event("write", Some(pane_id), text);
        Ok(true)
    }

    pub async fn run(self) {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(
            self.cfg.watcher.poll_secs.max(1),
        ));
        loop {
            tick.tick().await;
            if !self.iterm.is_running().await {
                tracing::debug!("iTerm2 not running");
                continue;
            }
            if let Err(e) = self.poll_once().await {
                tracing::warn!("poll failed: {e:#}");
            }
        }
    }

    pub async fn docker_loop(self) {
        let cfg = self.cfg.docker.clone();
        let mut failures = 0u32;
        let mut tick =
            tokio::time::interval(std::time::Duration::from_secs(cfg.check_every_secs.max(10)));
        loop {
            tick.tick().await;
            let ok = crate::recovery::docker_ok(cfg.timeout_secs).await;
            let before = failures;
            failures = if ok { 0 } else { failures + 1 };
            if before != failures {
                let _ = self
                    .store
                    .event("docker", None, &format!("ok={ok} failures={failures}"));
            }
            if ok && before > 0 || !ok {
                self.emit(Signal::DockerHealth {
                    ok,
                    consecutive_failures: failures,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_panes_announce_only_attention_states() {
        assert!(should_announce(
            true,
            PaneState::Working,
            PaneState::WaitingForUser
        ));
        assert!(!should_announce(
            true,
            PaneState::Working,
            PaneState::IdleAgent
        ));
        assert!(!should_announce(
            true,
            PaneState::Working,
            PaneState::Working
        ));
        assert!(should_announce(
            false,
            PaneState::Working,
            PaneState::IdleAgent
        ));
        assert!(!should_announce(
            false,
            PaneState::IdleAgent,
            PaneState::IdleAgent
        ));
    }
}
