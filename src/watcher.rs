//! The watcher owns the pane registry. It polls iTerm2, folds hook events in, classifies every
//! pane, and emits `Signal`s the invariant engine and reminders react to.

use anyhow::Result;
use chrono::Utc;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, RwLock};

use crate::config::Config;
use crate::hooks::{self, AgentEvent};
use crate::iterm::{Iterm, Session};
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

/// What a guarded write did. `written`: it passed the guard and was typed. `submitted`: whether
/// the text left the agent's input line after Enter (and at most one more Enter); `None` when
/// not written or not checked (a shell or unknown pane, a short text, an unreadable screen).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Written {
    pub written: bool,
    pub submitted: Option<bool>,
}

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
    /// Sessions a tab left for another Codex thread (a new Codex process, or `/resume`),
    /// deactivated after the poll.
    superseded: Arc<std::sync::Mutex<Vec<String>>>,
    /// One lock per pane, held across a whole `write_submit` (text, pause, Enter, check, retry)
    /// so two writers can't interleave their keys into one prompt.
    write_locks: Arc<std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    /// Hook events waiting to be ingested, in arrival order, by one task started on first use.
    hook_queue: Arc<std::sync::OnceLock<mpsc::Sender<Queued>>>,
}

/// One pane as a poll read it, before the registry is taken.
struct Probed {
    session: crate::iterm::Session,
    info: crate::iterm::TtyInfo,
    screen: String,
    /// When the screen was read; a hook at or after this is newer than `screen`.
    at: chrono::DateTime<Utc>,
}

/// A queued hook event (or `None`, a barrier) and who to tell once it is through.
type Queued = (Option<AgentEvent>, tokio::sync::oneshot::Sender<()>);

/// How long the user-precedence guard waits for queued hooks before it reads the registry.
const HOOK_SETTLE_FOR_WRITE: std::time::Duration = std::time::Duration::from_secs(1);

/// Hook events the queue holds before it drops new ones (hooks are best-effort).
const HOOK_QUEUE_DEPTH: usize = 1024;

impl<I: Iterm + Clone + 'static> Watcher<I> {
    pub fn new(cfg: Arc<Config>, iterm: I, store: Store) -> Result<Self> {
        let sessions = Sessions::load(&Config::sessions_dir())?;
        let projects = Projects::load(&Config::projects_dir())?;
        Ok(Self::with_books(cfg, iterm, store, sessions, projects))
    }

    fn with_books(
        cfg: Arc<Config>,
        iterm: I,
        store: Store,
        sessions: Sessions,
        projects: Projects,
    ) -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            classifier: Arc::new(Classifier::new(&cfg.watcher)),
            cfg,
            iterm,
            store,
            registry: Arc::new(RwLock::new(HashMap::new())),
            sessions: Arc::new(RwLock::new(sessions)),
            projects: Arc::new(RwLock::new(projects)),
            signals: tx,
            cwd_cache: Arc::new(std::sync::Mutex::new(HashMap::new())),
            write_locks: Arc::default(),
            swept: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            codex: Arc::new(std::sync::Mutex::new(crate::codex::Tracker::default())),
            superseded: Arc::new(std::sync::Mutex::new(Vec::new())),
            hook_queue: Arc::default(),
        }
    }

    /// Queue a hook event for ingestion and return at once. `POST /hook` must not wait on the
    /// registry lock, which a poll holds while it updates every pane (issue #20). One task drains
    /// the queue so events from one agent keep their order (SessionStart before UserPromptSubmit).
    /// The receiver fires once this event is ingested (or dropped). Must run inside a Tokio runtime.
    pub fn ingest_later(&self, ev: AgentEvent) -> tokio::sync::oneshot::Receiver<()> {
        let (done, ingested) = tokio::sync::oneshot::channel();
        // The drain task holds a clone of this watcher, and with it the sender, so it runs for
        // the life of the process (one idle task per test rig).
        let tx = self.hook_queue.get_or_init(|| {
            let (tx, mut rx) = mpsc::channel::<Queued>(HOOK_QUEUE_DEPTH);
            let w = self.clone();
            tokio::spawn(async move {
                while let Some((ev, done)) = rx.recv().await {
                    if let Some(ev) = ev {
                        w.ingest(ev).await;
                    }
                    let _ = done.send(());
                }
            });
            tx
        });
        if let Err(e) = tx.try_send((Some(ev), done)) {
            tracing::warn!("hook queue full or closed, dropping event: {e}");
        }
        ingested
    }

    /// Ingest `ev` after every hook already queued, and wait for it. Falls back to ingesting at
    /// once if the queue is full, so the event is never dropped.
    async fn ingest_in_order(&self, ev: AgentEvent) {
        let tx = self.hook_queue.get().cloned();
        match tx {
            None => self.ingest(ev).await,
            Some(tx) => {
                let (done, ingested) = tokio::sync::oneshot::channel();
                match tx.try_send((Some(ev), done)) {
                    Ok(()) => {
                        let _ = ingested.await;
                    }
                    Err(mpsc::error::TrySendError::Full((Some(ev), _)))
                    | Err(mpsc::error::TrySendError::Closed((Some(ev), _))) => {
                        self.ingest(ev).await
                    }
                    Err(_) => {}
                }
            }
        }
    }

    /// Wait (up to `wait`) until every hook queued before this call has been ingested. The
    /// user-precedence guard calls it so a `UserPromptSubmit` that was posted first but is still
    /// queued is seen before a write decides the user is quiet. Best-effort: with the queue full,
    /// or a drain slower than `wait`, the guard reads the registry anyway (the pre-queue race).
    pub async fn hooks_settled(&self, wait: std::time::Duration) {
        let Some(tx) = self.hook_queue.get() else {
            return;
        };
        let (done, settled) = tokio::sync::oneshot::channel();
        if tx.try_send((None, done)).is_ok() {
            let _ = tokio::time::timeout(wait, settled).await;
        }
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
        let probed = self.probe().await?;
        self.apply_poll(probed).await;
        Ok(())
    }

    /// Ask iTerm and the OS about every pane without holding the registry: hooks and readers
    /// wait on that lock, and these calls are slow when iTerm or macOS is (issue #20).
    /// One snapshot (every pane and its screen) plus one process pass for all panes: a
    /// constant three subprocesses per poll, whatever the number of panes (issue #39).
    async fn probe(&self) -> Result<Vec<Probed>> {
        // Taken before the read, so a hook that lands during it counts as newer than the screen.
        let at = Utc::now();
        let shots = self.iterm.snapshot().await?;
        let sessions: Vec<Session> = shots.iter().map(|(s, _)| s.clone()).collect();
        let mut infos = self.iterm.inspect_all(&sessions).await;
        Ok(shots
            .into_iter()
            .map(|(session, screen)| Probed {
                info: infos.remove(&session.id).unwrap_or_default(),
                session,
                screen,
                at,
            })
            .collect())
    }

    /// Apply a probe to the registry. A hook ingested after a pane was read is newer than its
    /// screen: the read happened first, so it must not undo the hook (issue #20 review).
    async fn apply_poll(&self, probed: Vec<Probed>) {
        let now = Utc::now();
        let mut reg = self.registry.write().await;

        let live: std::collections::HashSet<String> =
            probed.iter().map(|p| p.session.id.clone()).collect();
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
        for Probed {
            session: s,
            info,
            screen,
            at: read_at,
        } in probed
        {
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

            // Foreground process + cwd (probed above); cwd from hooks wins when present.
            entry.foreground = info.command.clone();
            if entry.cwd.is_none() || entry.last_hook_at.is_none() {
                if let Some(c) = info.cwd {
                    entry.cwd = Some(c);
                }
            }
            entry.provider = detect_provider(&s.name, &info.command);
            if entry.provider == crate::snapshot::Provider::Codex {
                if let Some(cwd) = entry.cwd.clone() {
                    // The start time counts only when the foreground process is Codex itself, not
                    // a child it put in the foreground for a moment.
                    let started = info.started.filter(|_| info.command.contains("codex"));
                    codex_events.extend(self.codex_sync(&s.id, &cwd, started, s.processing, now));
                }
            } else if let Ok(mut c) = self.codex.lock() {
                // Not (or no longer) a Codex tab: its Codex homes stop being read (#32).
                c.leave(&s.id);
            }

            // A prompt since this screen was read started a new turn (and cleared `completed_at`):
            // completion text on the older screen belongs to the turn before it. Other hooks
            // don't conflict with a completion, so they don't suppress it.
            let prompt_since_read = entry.last_user_input.is_some_and(|u| u >= read_at);
            let fresh = entry.observe(screen, self.classifier.low_entropy_threshold, now);
            if !fresh.is_empty()
                && !prompt_since_read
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
        // Behind hooks already queued, so an older routed PostToolUse can't land after a newer
        // synthetic Stop and revive the session (review of PR #24).
        for ev in codex_events {
            self.ingest_in_order(ev).await;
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
            agent: None,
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
    pub async fn ingest(&self, mut ev: AgentEvent) {
        if ev.provider == crate::snapshot::Provider::Codex && !ev.synthetic {
            // Codex hooks run in its shared app-server: their ITERM_SESSION_ID is the tab that
            // started it. Route by thread to the tab showing it; turns come from the rollout.
            let routed = ev
                .session_id
                .as_deref()
                .and_then(|sid| self.codex.lock().ok().and_then(|c| c.pane_of(sid)));
            let activity = matches!(
                ev.event.as_str(),
                "PostToolUse" | "PreToolUse" | "Notification"
            );
            match routed {
                Some(pane) if activity => ev.pane_id = pane,
                _ => {
                    let _ = self.store.event(
                        "hook_unrouted",
                        Some(&ev.pane_id),
                        &format!(
                            "codex {} {}",
                            ev.event,
                            ev.session_id.as_deref().unwrap_or("")
                        ),
                    );
                    return;
                }
            }
        }
        let mut reg = self.registry.write().await;
        let Some(p) = reg.get_mut(&ev.pane_id) else {
            tracing::debug!(pane = %ev.pane_id, event = %ev.event, "hook for unknown pane");
            let _ = self
                .store
                .event("hook_orphan", Some(&ev.pane_id), &ev.event);
            return;
        };
        if ev.provider != crate::snapshot::Provider::Codex && ev.runs_in(&p.tty) == Some(false) {
            // A `claude -p` run or a fork started from inside the tab's session (or by the
            // daemon) inherited the tab id. It is not the tab's session: never bind it there.
            let a = ev.agent.as_ref();
            let _ = self.store.event(
                "hook_child",
                Some(&ev.pane_id),
                &format!(
                    "{} {} pid {} tty {}",
                    ev.event,
                    ev.session_id.as_deref().unwrap_or(""),
                    a.map(|a| a.pid).unwrap_or(0),
                    a.and_then(|a| a.tty.as_deref()).unwrap_or("none"),
                ),
            );
            return;
        }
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
            // The session is running in this tab again (resumed after it went inactive or was
            // closed): the same record comes back; the closure clears unless it was `keep`. An
            // idle Notification is not new work and does not undo a decision.
            if !is_end && event_name != "Notification" && !r.state.is_live() {
                r.transition(
                    SessionState::Active,
                    &format!("activity in its tab ({event_name})"),
                    now,
                );
            }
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
            ) && r.state.is_live()
                && r.state != SessionState::Active
            {
                // Live but stopped or completed: working again. (Non-live records were revived
                // above, or deliberately not, for a Notification.)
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
            let sid = match &ev.session_id {
                Some(id) => Some(id.clone()),
                None => self
                    .sessions
                    .read()
                    .await
                    .by_pane(&ev.pane_id)
                    .map(|r| r.id.clone()),
            };
            if let Some(sid) = sid {
                self.deactivate(&sid, "agent session ended").await;
            }
        }
    }

    /// Whether the "user takes precedence" rule lets us type into a pane now: the agent is idle
    /// and the user has not touched it recently.
    async fn writable(&self, pane_id: &str) -> Result<bool> {
        self.hooks_settled(HOOK_SETTLE_FOR_WRITE).await;
        let reg = self.registry.read().await;
        let Some(p) = reg.get(pane_id) else {
            anyhow::bail!("unknown pane {pane_id}")
        };
        let quiet = !p.user_recently_active(self.cfg.policy.user_quiet_secs as i64, Utc::now());
        let idle = matches!(p.state, PaneState::IdleAgent | PaneState::IdleShell);
        Ok(quiet && idle && !p.processing)
    }

    /// Type into a pane only when the agent is idle and the user has not touched it recently.
    /// This is the "user takes precedence" rule; every write goes through here.
    pub async fn safe_write(&self, pane_id: &str, text: &str) -> Result<Written> {
        self.write_submit(pane_id, text, false).await
    }

    /// Type `text` and press Enter, guarded unless `force`. In an agent pane, then check it was
    /// submitted: after `policy.submit_verify_ms`, if the text still sits in the composer and
    /// iTerm2 doesn't report the pane busy, press Enter once more (through the guard unless
    /// `force`). Shell panes get one Enter only: the prompt echo of a running command looks like
    /// unsent text, and a second Enter would go to that command.
    pub async fn write_submit(&self, pane_id: &str, text: &str, force: bool) -> Result<Written> {
        let lock = {
            let mut locks = self.write_locks.lock().unwrap_or_else(|e| e.into_inner());
            locks.entry(pane_id.to_string()).or_default().clone()
        };
        let _held = lock.lock().await;
        if !force && !self.writable(pane_id).await? {
            let _ = self
                .store
                .event("write_refused", Some(pane_id), "pane busy or user active");
            return Ok(Written::default());
        }
        self.iterm.write_text(pane_id, text, true).await?;
        let kind = if force { "write_forced" } else { "write" };
        let _ = self.store.event(kind, Some(pane_id), text);
        let agent = {
            let reg = self.registry.read().await;
            reg.get(pane_id).is_some_and(|p| p.provider.is_agent())
        };
        let submitted = if agent {
            self.verify_submitted(pane_id, text, force).await
        } else {
            None
        };
        if submitted == Some(false) {
            let _ = self.store.event(
                "write_unsubmitted",
                Some(pane_id),
                "text still on the input line after Enter twice",
            );
        }
        Ok(Written {
            written: true,
            submitted,
        })
    }

    async fn verify_submitted(&self, pane_id: &str, text: &str, force: bool) -> Option<bool> {
        let wait = std::time::Duration::from_millis(self.cfg.policy.submit_verify_ms);
        let screen = || async {
            tokio::time::sleep(wait).await;
            self.iterm
                .contents(pane_id)
                .await
                .map_err(|e| tracing::warn!("re-read {pane_id} after write: {e:#}"))
                .ok()
        };
        let first = screen().await?;
        if !crate::iterm::still_on_input_line(&first, text)? {
            return Some(true);
        }
        // Anything else in the composer is the user typing: Enter would send their words too.
        if !crate::iterm::composer_holds_only(&first, text) {
            return Some(false);
        }
        // The registry is up to `poll_secs` old and predates the first Enter; ask iTerm2.
        let busy = match self.iterm.list_sessions().await {
            Ok(v) => v.iter().any(|s| s.id == pane_id && s.processing),
            Err(_) => true,
        };
        if busy {
            return None;
        }
        if !force && !self.writable(pane_id).await.unwrap_or(false) {
            return Some(false);
        }
        if let Err(e) = self
            .iterm
            .write_text(pane_id, crate::iterm::ENTER, false)
            .await
        {
            tracing::warn!("second Enter into {pane_id}: {e:#}");
            return Some(false);
        }
        let _ = self.store.event("write_enter_retry", Some(pane_id), "");
        let after = screen().await?;
        crate::iterm::still_on_input_line(&after, text).map(|still| !still)
    }

    pub async fn run(self) {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(
            self.cfg.watcher.poll_secs.max(crate::config::MIN_POLL_SECS),
        ));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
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
            tokio::time::interval(std::time::Duration::from_secs(cfg.check_every_secs.max(60)));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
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
            if !ok || before > 0 {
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
    use crate::hooks::AgentProc;
    use crate::iterm::FakeIterm;
    use crate::session::Decision;
    use crate::snapshot::Provider;

    struct Rig {
        w: Watcher<FakeIterm>,
        _dir: tempfile::TempDir,
    }

    /// A watcher over temp books with panes `(id, tty)` in its registry.
    fn rig(panes: &[(&str, &str)]) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let w = Watcher::with_books(
            Arc::new(Config::default()),
            FakeIterm {
                dir: dir.path().join("fake"),
            },
            Store::open_in_memory().unwrap(),
            Sessions::load(&dir.path().join("sessions")).unwrap(),
            Projects::load(&dir.path().join("projects")).unwrap(),
        );
        {
            let mut reg = w.registry.try_write().unwrap();
            for (i, (id, tty)) in panes.iter().enumerate() {
                let s = crate::iterm::Session {
                    id: id.to_string(),
                    window: 1,
                    tab: i as i64 + 1,
                    name: format!("tab {id}"),
                    tty: tty.to_string(),
                    processing: false,
                    at_prompt: true,
                };
                reg.insert(id.to_string(), PaneHistory::new(&s, Utc::now()));
            }
        }
        Rig { w, _dir: dir }
    }

    fn hook(
        provider: Provider,
        pane: &str,
        event: &str,
        sid: &str,
        agent: Option<AgentProc>,
    ) -> AgentEvent {
        AgentEvent {
            at: Utc::now(),
            provider,
            pane_id: pane.into(),
            event: event.into(),
            session_id: Some(sid.into()),
            transcript_path: None,
            cwd: None,
            tool_name: None,
            prompt: None,
            message: None,
            synthetic: false,
            agent,
        }
    }

    fn tab_agent(tty: &str) -> Option<AgentProc> {
        Some(AgentProc {
            pid: 100,
            tty: Some(tty.into()),
            foreground: true,
            multiplexed: false,
        })
    }

    fn child_agent() -> Option<AgentProc> {
        Some(AgentProc {
            pid: 200,
            tty: None,
            foreground: false,
            multiplexed: false,
        })
    }

    async fn rec(w: &Watcher<FakeIterm>, id: &str) -> Option<crate::session::SessionRecord> {
        w.sessions.read().await.map.get(id).cloned()
    }

    fn bind_codex(w: &Watcher<FakeIterm>, pane: &str, thread: &str) {
        let now = Utc::now();
        w.codex.lock().unwrap().bindings.insert(
            pane.into(),
            crate::codex::Binding {
                thread: crate::codex::CodexThread {
                    id: thread.into(),
                    rollout_path: format!("/nonexistent/{thread}.jsonl"),
                    cwd: "/w".into(),
                    title: String::new(),
                    first_user_message: String::new(),
                    git_branch: None,
                    source: "cli".into(),
                    created: now,
                    updated: now,
                },
                how: "started",
                offset: 0,
                proc_started: None,
                in_turn: false,
            },
        );
    }

    fn synthetic(pane: &str, event: &str, thread: &str) -> AgentEvent {
        AgentEvent {
            synthetic: true,
            ..hook(Provider::Codex, pane, event, thread, None)
        }
    }

    /// `POST /hook` queues instead of waiting on the registry a poll holds; the queue still
    /// ingests every event, in order, once the lock is free (issue #20).
    #[tokio::test]
    async fn queued_hooks_do_not_wait_on_the_poll_lock_and_are_ingested_in_order() {
        let r = rig(&[("E1B1688D", "/dev/ttys005")]);
        let w = &r.w;
        let poll = w.registry.write().await;
        let t = std::time::Instant::now();
        let mut last = None;
        for ev in ["SessionStart", "UserPromptSubmit", "PostToolUse"] {
            last = Some(w.ingest_later(hook(
                Provider::Claude,
                "E1B1688D",
                ev,
                "queued",
                tab_agent("ttys005"),
            )));
        }
        assert!(t.elapsed() < std::time::Duration::from_millis(50));
        let mut last = last.unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(100), &mut last)
                .await
                .is_err(),
            "nothing is ingested while the poll holds the registry"
        );
        drop(poll);
        tokio::time::timeout(std::time::Duration::from_secs(2), last)
            .await
            .expect("ingested after the poll")
            .unwrap();
        let rec = rec(w, "queued").await.expect("session recorded");
        assert_eq!(rec.state, SessionState::Active);
        assert_eq!(rec.user_prompts, 1);
        assert!(w.registry.read().await["E1B1688D"].last_hook_at.is_some());
    }

    /// A poll reads screens before it takes the registry. A prompt ingested between the read and
    /// the apply is newer than the screen, so the previous turn's completion text on that screen
    /// must not mark the new turn Completed (review of PR #24). Other hooks in between don't
    /// cancel the completion.
    #[tokio::test]
    async fn a_prompt_after_the_screen_read_wins_over_its_completion_text() {
        for (between, want) in [
            (None, SessionState::Completed),
            (Some("UserPromptSubmit"), SessionState::Active),
            (Some("PostToolUse"), SessionState::Completed),
        ] {
            let r = write_rig(Provider::Claude, "done. Closes #20\n> ");
            let w = &r.w;
            w.ingest(hook(
                Provider::Claude,
                "P",
                "SessionStart",
                "s",
                tab_agent("ttys001"),
            ))
            .await;
            let probed = w.probe().await.unwrap();
            if let Some(ev) = between {
                w.ingest(hook(Provider::Claude, "P", ev, "s", tab_agent("ttys001")))
                    .await;
            }
            w.apply_poll(probed).await;
            let state = rec(w, "s").await.unwrap().state;
            let completed = w.registry.read().await["P"].completed_at.is_some();
            assert_eq!(state, want, "{between:?} between read and apply");
            assert_eq!(completed, want == SessionState::Completed, "{between:?}");
        }
    }

    /// The user-precedence guard waits for hooks already queued, not only the one at the head:
    /// a `UserPromptSubmit` stuck behind another event must still refuse the write (review of
    /// PR #24).
    #[tokio::test]
    async fn the_write_guard_sees_a_prompt_still_queued_behind_another_hook() {
        let r = write_rig(Provider::Claude, "> ");
        let w = r.w.clone();
        assert!(w.writable("P").await.unwrap(), "idle and quiet: writable");
        let poll = w.registry.write().await;
        let _first = w.ingest_later(hook(
            Provider::Claude,
            "P",
            "PostToolUse",
            "s",
            tab_agent("ttys001"),
        ));
        let prompt = w.ingest_later(hook(
            Provider::Claude,
            "P",
            "UserPromptSubmit",
            "s",
            tab_agent("ttys001"),
        ));
        // Let the drain task queue on the lock with the first event.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let guard = tokio::spawn({
            let w = w.clone();
            async move { w.writable("P").await.unwrap() }
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        drop(poll);
        assert!(!guard.await.unwrap(), "the queued prompt refuses the write");
        prompt.await.unwrap();
    }

    /// Synthetic Codex events from a poll go behind hooks already queued: a routed PostToolUse
    /// posted first is ingested before the poll's synthetic Stop (review of PR #24).
    #[tokio::test]
    async fn synthetic_codex_events_do_not_overtake_queued_hooks() {
        let r = rig(&[("P2", "/dev/ttys009")]);
        let w = r.w.clone();
        bind_codex(&w, "P2", "codex-t");
        let poll = w.registry.write().await;
        // Another hook at the head of the queue, so the routed one waits in the queue, not on the lock.
        let _head = w.ingest_later(hook(
            Provider::Claude,
            "NOPE",
            "Notification",
            "other",
            None,
        ));
        let posted = w.ingest_later(hook(
            Provider::Codex,
            "ELSEWHERE",
            "PostToolUse",
            "codex-t",
            None,
        ));
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let synthetic_stop = tokio::spawn({
            let w = w.clone();
            async move { w.ingest_in_order(synthetic("P2", "Stop", "codex-t")).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        drop(poll);
        synthetic_stop.await.unwrap();
        posted.await.unwrap();
        let kinds: Vec<String> = w
            .store
            .recent_events(10)
            .unwrap()
            .into_iter()
            .rev()
            .map(|e| e.kind)
            .filter(|k| k.starts_with("hook:"))
            .collect();
        assert_eq!(kinds, ["hook:PostToolUse", "hook:Stop"]);
    }

    #[tokio::test]
    async fn a_child_claude_never_binds_to_the_parents_tab() {
        let r = rig(&[("E1B1688D", "/dev/ttys005")]);
        let w = &r.w;
        for ev in ["SessionStart", "UserPromptSubmit"] {
            w.ingest(hook(
                Provider::Claude,
                "E1B1688D",
                ev,
                "parent",
                tab_agent("ttys005"),
            ))
            .await;
        }
        // `claude -p` runs and a harvest fork started from the parent's Bash tool, same tab id.
        for child in ["probe", "fork"] {
            for ev in [
                "SessionStart",
                "UserPromptSubmit",
                "PostToolUse",
                "Stop",
                "SessionEnd",
            ] {
                w.ingest(hook(Provider::Claude, "E1B1688D", ev, child, child_agent()))
                    .await;
            }
        }
        // A claude on another terminal (the daemon's own pty run) carrying the tab id.
        w.ingest(hook(
            Provider::Claude,
            "E1B1688D",
            "SessionStart",
            "elsewhere",
            tab_agent("ttys011"),
        ))
        .await;
        let p = rec(w, "parent").await.unwrap();
        assert_eq!(p.state, SessionState::Active);
        assert_eq!(p.pane_id.as_deref(), Some("E1B1688D"));
        for other in ["probe", "fork", "elsewhere", "pane:E1B1688D"] {
            assert!(
                rec(w, other).await.is_none(),
                "{other} must not have a record"
            );
        }
        assert_eq!(
            w.registry.read().await["E1B1688D"]
                .agent_session_id
                .as_deref(),
            Some("parent")
        );
        // An older relay that does not report the agent still binds by pane id.
        w.ingest(hook(
            Provider::Claude,
            "E1B1688D",
            "UserPromptSubmit",
            "parent",
            None,
        ))
        .await;
        assert_eq!(rec(w, "parent").await.unwrap().user_prompts, 2);
    }

    fn probed(id: &str, command: &str, cwd: &std::path::Path) -> Probed {
        Probed {
            session: crate::iterm::Session {
                id: id.into(),
                window: 1,
                tab: 1,
                name: format!("tab {id}"),
                tty: "/dev/ttys009".into(),
                processing: false,
                at_prompt: true,
            },
            info: crate::iterm::TtyInfo {
                pid: Some(1),
                command: command.into(),
                cwd: Some(cwd.to_string_lossy().into_owned()),
                started: None,
            },
            screen: String::new(),
            at: Utc::now(),
        }
    }

    /// No Codex tab: polls read no Codex home, however its state db changes. A Codex tab reads
    /// its home once and then only after a change; when Codex exits the reads stop (#32).
    #[tokio::test]
    async fn polls_read_codex_homes_only_while_a_codex_tab_is_open() {
        let r = rig(&[]);
        let w = &r.w;
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join(".codex");
        std::fs::create_dir_all(home.join("sessions")).unwrap();
        let db = home.join("state_5.sqlite");
        let write = |id: &str| {
            let c = rusqlite::Connection::open(&db).unwrap();
            c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS threads (id TEXT, rollout_path TEXT, cwd TEXT, created_at INTEGER, updated_at INTEGER);").unwrap();
            let now = Utc::now().timestamp();
            c.execute(
                "INSERT INTO threads VALUES (?1, '/nonexistent/r.jsonl', ?2, ?3, ?3)",
                rusqlite::params![id, d.path().to_string_lossy(), now],
            )
            .unwrap();
        };
        write("t1");
        *w.codex.lock().unwrap() = crate::codex::Tracker::isolated(home.clone());
        let reads = || w.codex.lock().unwrap().reads();
        let poll = |command: &'static str| {
            let p = probed("P1", command, d.path());
            async move {
                w.codex.lock().unwrap().expire();
                w.apply_poll(vec![p]).await
            }
        };
        for _ in 0..3 {
            poll("-zsh").await;
            write("t-more");
        }
        assert_eq!(reads(), 0, "no Codex tab: no reads");
        poll("codex").await;
        assert_eq!(reads(), 1);
        assert!(
            w.codex.lock().unwrap().bindings.contains_key("P1"),
            "the tab bound"
        );
        poll("codex").await;
        poll("codex").await;
        assert_eq!(reads(), 1, "unchanged: no reopen");
        write("t2");
        poll("codex").await;
        assert_eq!(reads(), 2, "changed: read again");
        poll("-zsh").await;
        write("t3");
        poll("-zsh").await;
        assert_eq!(reads(), 2, "Codex exited: no reads");
    }

    #[tokio::test]
    async fn codex_hooks_route_by_thread_not_by_the_app_servers_tab() {
        // 03B2D437 started Codex's app-server, so every Codex hook carries its tab id.
        let r = rig(&[("03B2D437", "/dev/ttys001"), ("CDD71CE8", "/dev/ttys002")]);
        let w = &r.w;
        bind_codex(w, "03B2D437", "t-effectful");
        bind_codex(w, "CDD71CE8", "t-court");
        w.ingest(synthetic("03B2D437", "SessionStart", "t-effectful"))
            .await;
        w.ingest(synthetic("CDD71CE8", "SessionStart", "t-court"))
            .await;
        for _ in 0..3 {
            for t in ["t-court", "t-effectful"] {
                w.ingest(hook(
                    Provider::Codex,
                    "03B2D437",
                    "PostToolUse",
                    t,
                    child_agent(),
                ))
                .await;
            }
        }
        // Turns come from the rollout, never twice from the hook; unbound threads go nowhere.
        w.ingest(hook(Provider::Codex, "03B2D437", "Stop", "t-court", None))
            .await;
        w.ingest(hook(
            Provider::Codex,
            "03B2D437",
            "PostToolUse",
            "t-desktop",
            None,
        ))
        .await;
        let (e, c) = (
            rec(w, "t-effectful").await.unwrap(),
            rec(w, "t-court").await.unwrap(),
        );
        assert_eq!(
            (e.state, e.pane_id.as_deref()),
            (SessionState::Active, Some("03B2D437"))
        );
        assert_eq!(
            (c.state, c.pane_id.as_deref()),
            (SessionState::Active, Some("CDD71CE8"))
        );
        assert!(c.stops.is_empty());
        assert!(e
            .history
            .iter()
            .chain(&c.history)
            .all(|t| t.to != SessionState::Inactive));
        assert!(rec(w, "t-desktop").await.is_none());
        let tr = w.codex.lock().unwrap();
        assert_eq!(tr.pane_of("t-effectful").as_deref(), Some("03B2D437"));
        assert_eq!(tr.pane_of("t-court").as_deref(), Some("CDD71CE8"));
        drop(tr);
        assert!(w.superseded.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn new_activity_brings_the_same_record_back() {
        let r = rig(&[("P1", "/dev/ttys001"), ("P2", "/dev/ttys002")]);
        let w = &r.w;
        // Claude: closed with a harvest request, then the user resumes it and types.
        w.ingest(hook(
            Provider::Claude,
            "P1",
            "UserPromptSubmit",
            "claude-s",
            tab_agent("ttys001"),
        ))
        .await;
        w.deactivate("claude-s", "pane closed").await;
        w.sessions
            .write()
            .await
            .map
            .get_mut("claude-s")
            .unwrap()
            .decide(Decision::CloseRequest, "", Utc::now());
        w.ingest(hook(
            Provider::Claude,
            "P1",
            "UserPromptSubmit",
            "claude-s",
            tab_agent("ttys001"),
        ))
        .await;
        let c = rec(w, "claude-s").await.unwrap();
        assert_eq!(c.state, SessionState::Active);
        assert!(c.closure.is_none() && c.inactive_reason.is_none() && c.closed_at.is_none());
        assert_eq!(c.user_prompts, 2);
        // An idle Notification is not new work: a decided session stays decided.
        w.deactivate("claude-s", "agent session ended").await;
        w.sessions
            .write()
            .await
            .map
            .get_mut("claude-s")
            .unwrap()
            .decide(Decision::CloseSkip, "", Utc::now());
        w.ingest(hook(
            Provider::Claude,
            "P1",
            "Notification",
            "claude-s",
            tab_agent("ttys001"),
        ))
        .await;
        let c = rec(w, "claude-s").await.unwrap();
        assert_eq!(c.state, SessionState::Closed);
        assert_eq!(c.closure.map(|c| c.decision), Some(Decision::CloseSkip));
        w.ingest(hook(
            Provider::Claude,
            "P1",
            "UserPromptSubmit",
            "claude-s",
            tab_agent("ttys001"),
        ))
        .await;
        // A Stop is activity too: an inactive session that finishes a turn is stopped, not inactive.
        w.deactivate("claude-s", "agent session ended").await;
        w.ingest(hook(
            Provider::Claude,
            "P1",
            "Stop",
            "claude-s",
            tab_agent("ttys001"),
        ))
        .await;
        assert_eq!(
            rec(w, "claude-s").await.unwrap().state,
            SessionState::Stopped
        );

        // Codex: a resumed thread whose rollout moves again; `keep` survives.
        bind_codex(w, "P2", "codex-t");
        w.ingest(synthetic("P2", "SessionStart", "codex-t")).await;
        w.deactivate("codex-t", "its tab switched to another Codex thread")
            .await;
        w.sessions
            .write()
            .await
            .map
            .get_mut("codex-t")
            .unwrap()
            .decide(Decision::Keep, "", Utc::now());
        w.ingest(synthetic("P2", "UserPromptSubmit", "codex-t"))
            .await;
        let k = rec(w, "codex-t").await.unwrap();
        assert_eq!(k.state, SessionState::Active);
        assert_eq!(k.closure.map(|c| c.decision), Some(Decision::Keep));
        w.sessions
            .write()
            .await
            .map
            .get_mut("codex-t")
            .unwrap()
            .decide(Decision::CloseSkip, "", Utc::now());
        w.ingest(synthetic("P2", "Stop", "codex-t")).await;
        let k = rec(w, "codex-t").await.unwrap();
        assert_eq!(k.state, SessionState::Stopped);
        assert!(k.closure.is_none());
        assert_eq!(w.sessions.read().await.map.len(), 2, "no new records");
    }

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

    /// A watcher whose fake iTerm has one idle pane `P` of `provider` showing `screen`, checking
    /// submission without waiting.
    fn write_rig(provider: Provider, screen: &str) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeIterm {
            dir: dir.path().join("fake"),
        };
        std::fs::create_dir_all(&fake.dir).unwrap();
        fake.save(&[crate::iterm::FakeSession {
            id: "P".into(),
            screen: screen.into(),
            ..Default::default()
        }])
        .unwrap();
        let mut cfg = Config::default();
        cfg.policy.submit_verify_ms = 0;
        let w = Watcher::with_books(
            Arc::new(cfg),
            fake,
            Store::open_in_memory().unwrap(),
            Sessions::load(&dir.path().join("sessions")).unwrap(),
            Projects::load(&dir.path().join("projects")).unwrap(),
        );
        {
            let s = crate::iterm::Session {
                id: "P".into(),
                window: 1,
                tab: 1,
                name: "pane".into(),
                tty: "/dev/ttys001".into(),
                processing: false,
                at_prompt: false,
            };
            let mut p = PaneHistory::new(&s, Utc::now());
            p.provider = provider;
            p.state = if provider.is_agent() {
                PaneState::IdleAgent
            } else {
                PaneState::IdleShell
            };
            w.registry.try_write().unwrap().insert("P".into(), p);
        }
        Rig { w, _dir: dir }
    }

    fn typed(r: &Rig) -> Vec<String> {
        std::fs::read_to_string(r.w.iterm.dir.join("writes.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    }

    const PROMPT: &str = "Report self-improvement findings for this session.";

    #[tokio::test]
    async fn write_types_text_then_a_separate_enter() {
        let r = write_rig(Provider::Codex, "• Done.\n\n› Ask Codex to do anything\n");
        let w = r.w.safe_write("P", PROMPT).await.unwrap();
        assert_eq!(
            w,
            Written {
                written: true,
                submitted: Some(true)
            }
        );
        assert_eq!(typed(&r), [PROMPT, "\r"]);
    }

    #[tokio::test]
    async fn write_presses_enter_again_when_text_stays_on_input_line() {
        let r = write_rig(
            Provider::Codex,
            &format!("• Done.\n\n› {PROMPT}\n\n  ⏎ send\n"),
        );
        let w = r.w.safe_write("P", PROMPT).await.unwrap();
        assert!(w.written);
        assert_eq!(
            w.submitted,
            Some(false),
            "the fake screen never clears, so it reports unsubmitted"
        );
        assert_eq!(typed(&r), [PROMPT, "\r", "\r"], "exactly one extra Enter");
        let events = r.w.store.recent_events(20).unwrap();
        assert!(events.iter().any(|e| e.kind == "write_enter_retry"));
        assert!(events.iter().any(|e| e.kind == "write_unsubmitted"));
    }

    #[tokio::test]
    async fn shell_panes_get_one_enter_even_when_the_echo_looks_unsent() {
        // starship/pure `❯` prompt: the running command's echo matches the text.
        let r = write_rig(
            Provider::Shell,
            "❯ make deploy\nbuilding…\nProceed? [Y/n]\n",
        );
        let w = r.w.safe_write("P", "make deploy").await.unwrap();
        assert_eq!(
            w,
            Written {
                written: true,
                submitted: None
            }
        );
        assert_eq!(typed(&r), ["make deploy", "\r"]);
    }

    #[tokio::test]
    async fn no_retry_when_the_user_is_typing_in_the_composer() {
        let r = write_rig(Provider::Codex, &format!("› {PROMPT} and also che\n"));
        let w = r.w.safe_write("P", PROMPT).await.unwrap();
        assert_eq!(w.submitted, Some(false));
        assert_eq!(typed(&r), [PROMPT, "\r"], "no Enter over the user's words");
    }

    #[tokio::test]
    async fn no_retry_once_iterm_reports_the_pane_busy() {
        // The registry still says idle; iTerm2 already says processing.
        let r = write_rig(Provider::Codex, &format!("› {PROMPT}\n"));
        let mut v = r.w.iterm.load().unwrap();
        v[0].processing = true;
        r.w.iterm.save(&v).unwrap();
        let w = r.w.safe_write("P", PROMPT).await.unwrap();
        assert_eq!(w.submitted, None);
        assert_eq!(typed(&r), [PROMPT, "\r"]);
    }

    #[tokio::test]
    async fn refused_write_types_nothing_and_force_bypasses_the_guard() {
        let r = write_rig(Provider::Codex, "› \n");
        r.w.registry.write().await.get_mut("P").unwrap().state = PaneState::Working;
        assert_eq!(
            r.w.safe_write("P", PROMPT).await.unwrap(),
            Written::default()
        );
        assert!(typed(&r).is_empty());
        let w = r.w.write_submit("P", PROMPT, true).await.unwrap();
        assert!(w.written);
        assert_eq!(w.submitted, Some(true));
        assert_eq!(typed(&r), [PROMPT, "\r"]);
    }
}
