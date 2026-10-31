//! The action engine: the plugin system. Actions come from `~/.iterm-orchestrator/actions/*.toml`
//! (built-ins, or registered by the agent with `register_action`); each names a trigger, a prompt,
//! and a mode. When a trigger fires the daemon records the action on the session, with a
//! transcript-marker hint; judgement belongs to the orchestrator agent (`mode = "agent"` queues
//! it on the agenda for the next run, `agent_now` runs the agent at once). `nudge` and `notify`
//! remain for deterministic actions. Also here: "done" notifications, attention notices,
//! compaction and docker health.

use chrono::{Duration, Utc};
use std::sync::Arc;

use crate::config::{ActionSpec, Config};
use crate::contact::Contact;
use crate::hooks::transcript_contains;
use crate::iterm::Iterm;
use crate::session::{ActionStatus, SessionRecord};
use crate::snapshot::{tail_lines, PaneHistory, PaneState};
use crate::watcher::{Signal, Watcher};

const TRANSCRIPT_SCAN_BYTES: u64 = 8 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Satisfied,
    Unsatisfied,
    NotApplicable,
}

/// Pure decision for one action against one session: `Satisfied` only when the action lists
/// markers and the transcript shows one; otherwise the agent judges it.
pub fn judge(action: &ActionSpec, session: &SessionRecord, pane: Option<&PaneHistory>) -> Verdict {
    if let Some(prev) = session.actions.get(&action.name) {
        if action.once_per_session && prev.status.is_acted() {
            return Verdict::NotApplicable;
        }
        if prev.status == ActionStatus::Pending {
            return Verdict::NotApplicable; // already queued
        }
    }
    let cwd = session
        .cwd
        .as_deref()
        .or(pane.and_then(|p| p.cwd.as_deref()));
    if !action.only_in_repo_with.is_empty() {
        let Some(cwd) = cwd else {
            return Verdict::NotApplicable;
        };
        if !action
            .only_in_repo_with
            .iter()
            .all(|m| std::path::Path::new(cwd).join(m).exists())
        {
            return Verdict::NotApplicable;
        }
    }
    let transcript = session
        .transcript_path
        .as_deref()
        .or(pane.and_then(|p| p.transcript_path.as_deref()));
    match transcript {
        Some(path)
            if !action.satisfied_by.is_empty()
                && transcript_contains(path, &action.satisfied_by, TRANSCRIPT_SCAN_BYTES) =>
        {
            Verdict::Satisfied
        }
        _ => Verdict::Unsatisfied,
    }
}

/// The trigger a signal fires: (trigger, pane, session when the signal names one).
pub fn trigger_of(sig: &Signal) -> Option<(&'static str, Option<String>, Option<String>)> {
    match sig {
        Signal::WorkCompleted { pane_id } => Some(("work_completed", Some(pane_id.clone()), None)),
        Signal::TurnComplete { pane_id, .. } => Some(("stop", Some(pane_id.clone()), None)),
        Signal::StateChanged {
            pane_id,
            to: PaneState::IdleAgent,
            ..
        } => Some(("pane_idle", Some(pane_id.clone()), None)),
        Signal::PaneClosed(id) => Some(("pane_closed", Some(id.clone()), None)),
        Signal::SessionInactive {
            session_id,
            pane_id,
            ..
        } => Some((
            "session_inactive",
            pane_id.clone(),
            Some(session_id.clone()),
        )),
        _ => None,
    }
}

/// Panes that finished and have sat idle long enough to be compacted.
pub fn compaction_candidates<'a>(cfg: &Config, panes: &'a [PaneHistory]) -> Vec<&'a PaneHistory> {
    let now = Utc::now();
    let after = Duration::seconds(cfg.policy.compact_after_secs as i64);
    panes
        .iter()
        .filter(|p| p.completed_at.is_some())
        .filter(|p| matches!(p.state, PaneState::IdleAgent | PaneState::IdleShell))
        .filter(|p| p.idle_since.map(|t| now - t >= after).unwrap_or(false))
        .filter(|p| !p.user_recently_active(cfg.policy.user_quiet_secs as i64, now))
        .collect()
}

pub struct Engine<I: Iterm + Clone + 'static> {
    pub cfg: Arc<Config>,
    pub watcher: Watcher<I>,
    pub contact: Contact,
    docker_restarts: u32,
}

impl<I: Iterm + Clone + 'static> Engine<I> {
    pub fn new(cfg: Arc<Config>, watcher: Watcher<I>, contact: Contact) -> Self {
        Self {
            cfg,
            watcher,
            contact,
            docker_restarts: 0,
        }
    }

    pub async fn run(mut self) {
        let mut rx = self.watcher.signals.subscribe();
        let mut sweep = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            tokio::select! {
                sig = rx.recv() => match sig {
                    Ok(sig) => self.handle(sig).await,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => tracing::warn!("engine lagged {n} signals"),
                    Err(_) => break,
                },
                _ = sweep.tick() => self.sweep().await,
            }
        }
    }

    async fn handle(&mut self, sig: Signal) {
        if let Signal::DockerHealth {
            ok,
            consecutive_failures,
        } = sig
        {
            self.docker(ok, consecutive_failures).await;
            return;
        }
        if let Signal::StateChanged { pane_id, to, .. } = &sig {
            self.attention(pane_id, *to).await;
        }
        self.done(&sig).await;
        let Some((trigger, pane_id, session_id)) = trigger_of(&sig) else {
            return;
        };
        let actions: Vec<ActionSpec> = Config::load_actions()
            .into_iter()
            .filter(|a| a.on == trigger)
            .collect();
        if actions.is_empty() {
            return;
        }
        let max_delay = actions.iter().map(|a| a.delay_secs).max().unwrap_or(0);
        if max_delay > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(max_delay)).await;
        }
        let pane = match &pane_id {
            Some(id) => self.watcher.registry.read().await.get(id).cloned(),
            None => None,
        };
        let session = {
            let book = self.watcher.sessions.read().await;
            match (&session_id, &pane_id) {
                (Some(sid), _) => book.map.get(sid).cloned(),
                (None, Some(pid)) => book.by_pane(pid).cloned(),
                _ => None,
            }
        };
        let Some(session) = session else { return };
        for a in actions {
            match judge(&a, &session, pane.as_ref()) {
                Verdict::NotApplicable => {}
                Verdict::Satisfied => {
                    self.record(
                        &session.id,
                        &a.name,
                        ActionStatus::Satisfied,
                        "markers present in the transcript",
                    )
                    .await
                }
                Verdict::Unsatisfied => self.act(&a, &session, pane.as_ref()).await,
            }
        }
    }

    /// "Something is done": a session completed its work, or finished a long turn.
    async fn done(&self, sig: &Signal) {
        if !self.cfg.policy.notify_done {
            return;
        }
        let (pane_id, what) = match sig {
            Signal::WorkCompleted { pane_id } => (pane_id, "completed its work".to_string()),
            Signal::TurnComplete {
                pane_id,
                turn_secs: Some(t),
            } if *t >= self.cfg.policy.notify_turn_secs as i64 => {
                (pane_id, format!("finished a {}-minute turn", t / 60))
            }
            _ => return,
        };
        let Some(p) = self.watcher.registry.read().await.get(pane_id).cloned() else {
            return;
        };
        let last = p
            .last_assistant_message
            .as_deref()
            .map(|m| {
                m.lines()
                    .filter(|l| !l.trim().is_empty())
                    .take(3)
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let _ = self
            .contact
            .notify(
                &format!("done:{pane_id}:{}", Utc::now().timestamp()),
                &format!("{} {what}", p.name),
                &last,
            )
            .await;
    }

    async fn record(&self, session_id: &str, action: &str, status: ActionStatus, detail: &str) {
        let mut s = self.watcher.sessions.write().await;
        if let Some(r) = s.map.get_mut(session_id) {
            r.set_action(action, status, detail, Utc::now());
            let _ = s.save(session_id);
        }
        let _ = self.watcher.store.log_invariant(
            action,
            Some(session_id),
            &format!("{status:?}").to_lowercase(),
            detail,
        );
    }

    async fn act(&self, a: &ActionSpec, session: &SessionRecord, pane: Option<&PaneHistory>) {
        let prompt = self
            .cfg
            .prompts
            .get(&a.prompt)
            .map(str::to_string)
            .unwrap_or_default();
        let where_ = pane
            .map(|p| p.name.clone())
            .unwrap_or_else(|| session.name.clone());
        let hint = if a.satisfied_by.is_empty() {
            format!("{} fired", a.on)
        } else {
            format!("{} fired; transcript markers absent", a.on)
        };
        let (status, detail) = match (a.mode.as_str(), pane) {
            ("nudge", Some(p)) if !prompt.is_empty() => {
                match self.watcher.safe_write(&p.id, prompt.trim()).await {
                    Ok(w) if w.written && w.submitted == Some(false) => (
                        ActionStatus::Pending,
                        format!(
                            "{hint}; typed prompt `{}` but it still sits on the input line",
                            a.prompt
                        ),
                    ),
                    Ok(w) if w.written => (
                        ActionStatus::Nudged,
                        format!("typed prompt `{}` into the pane", a.prompt),
                    ),
                    Ok(_) => (
                        ActionStatus::Pending,
                        format!("{hint}; pane busy or user active, left for the agent"),
                    ),
                    Err(e) => (
                        ActionStatus::Pending,
                        format!("{hint}; nudge failed: {e:#}"),
                    ),
                }
            }
            ("notify", _) => {
                let body = format!(
                    "{where_}: action `{}` after {}\n\nRun: iterm-orchestrator nudge {} {}",
                    a.name,
                    a.on,
                    session
                        .pane_id
                        .as_deref()
                        .map(|x| &x[..8.min(x.len())])
                        .unwrap_or("?"),
                    a.prompt
                );
                let _ = self
                    .contact
                    .notify(
                        &format!("{}:{}", a.name, session.id),
                        &format!("{}: {where_}", a.name),
                        &body,
                    )
                    .await;
                (ActionStatus::Notified, "user notified".into())
            }
            ("agent_now", _) => {
                let task = format!(
                    "Action `{}` fired for session `{}` ({where_}): {}\n\nIts prompt is `{}`:\n{}\n\nJudge it from the transcript and act within your rules; record the outcome with set_session_action.",
                    a.name, session.id, a.description, a.prompt, prompt
                );
                crate::agent::spawn_once(self.cfg.clone(), task, format!("action:{}", a.name));
                (
                    ActionStatus::Agent,
                    "handed to the orchestrator agent".into(),
                )
            }
            _ => (
                ActionStatus::Pending,
                format!("{hint}; queued for the orchestrator agent"),
            ),
        };
        self.record(&session.id, &a.name, status, &detail).await;
        let _ = self.watcher.store.event(
            &format!("action:{}", a.name),
            session.pane_id.as_deref(),
            &detail,
        );
    }

    async fn attention(&self, pane_id: &str, to: PaneState) {
        let pane = self.watcher.registry.read().await.get(pane_id).cloned();
        let Some(p) = pane else { return };
        let (key, subject, body) = match to {
            PaneState::WaitingForUser => ("waiting", format!("{} needs you", p.name), tail_lines(&p.screen, 6)),
            PaneState::Stalled => ("stalled", format!("{} looks stuck", p.name), "No screen change while processing. Consider checking it or restarting the session.".into()),
            PaneState::LowEntropyLoop => ("loop", format!("{} may be looping", p.name), tail_lines(&p.screen, 6)),
            _ => return,
        };
        let _ = self
            .contact
            .notify(&format!("{key}:{pane_id}"), &subject, &body)
            .await;
    }

    async fn sweep(&self) {
        if !self.cfg.invariants.compaction {
            return;
        }
        let panes = self.watcher.panes().await;
        let cands: Vec<PaneHistory> = compaction_candidates(&self.cfg, &panes)
            .into_iter()
            .cloned()
            .collect();
        for p in cands {
            let since = Utc::now() - Duration::hours(12);
            if self
                .watcher
                .store
                .invariant_seen("compaction", &p.id, "acted", since)
                .unwrap_or(false)
            {
                continue;
            }
            let summary = p.last_assistant_message.clone().unwrap_or_default();
            let _ = self
                .watcher
                .store
                .log_invariant("compaction", Some(&p.id), "acted", &summary);
            if self.cfg.policy.auto_compact {
                let _ = self.watcher.store.close_pane(&p.id, Some(&summary));
                let _ = self.watcher.store.event("compacted", Some(&p.id), &p.name);
                if let Err(e) = self.watcher.iterm.close_session(&p.id).await {
                    tracing::warn!("close {} failed: {e:#}", p.id);
                }
                let sid = self
                    .watcher
                    .sessions
                    .read()
                    .await
                    .by_pane(&p.id)
                    .map(|r| r.id.clone());
                if let Some(sid) = sid {
                    self.watcher
                        .deactivate(&sid, "compacted (pane closed by policy)")
                        .await;
                }
                let _ = self
                    .contact
                    .notify(
                        &format!("compact:{}", p.id),
                        "Compacted a finished session",
                        &format!("{} ({})", p.name, p.provider.as_str()),
                    )
                    .await;
            } else {
                let _ = self
                    .contact
                    .notify(
                        &format!("compact:{}", p.id),
                        "Finished session is idle",
                        &format!(
                            "{} has been idle since completion. Close it with: iterm-orchestrator close {}",
                            p.name,
                            &p.id[..8]
                        ),
                    )
                    .await;
            }
        }
    }

    async fn docker(&mut self, ok: bool, failures: u32) {
        let cfg = &self.cfg.docker;
        if ok {
            if failures == 0 {
                self.docker_restarts = 0;
            }
            return;
        }
        if failures < cfg.failures_before_frozen {
            return;
        }
        if self.docker_restarts >= cfg.restarts_before_reboot {
            let _ = self
                .contact
                .notify("docker:reboot", "Docker is frozen and restarts failed", "Docker Desktop did not recover after restarting it. Recommend: iterm-orchestrator recover mac --yes (saves a relaunch plan and restarts the Mac).")
                .await;
            return;
        }
        self.docker_restarts += 1;
        let _ = self
            .contact
            .notify(
                "docker:frozen",
                "Docker looks frozen",
                "Restarting Docker Desktop now.",
            )
            .await;
        match crate::recovery::restart_docker(cfg.timeout_secs).await {
            Ok(()) => {
                crate::recovery::log_restart(
                    "docker",
                    "frozen; restarted by iterm-orchestrator",
                    &[],
                );
                let _ = self.watcher.store.event("docker_restarted", None, "ok");
                let _ = self
                    .contact
                    .notify(
                        "docker:back",
                        "Docker is back",
                        "Docker Desktop restarted and the daemon answers again.",
                    )
                    .await;
            }
            Err(e) => {
                let _ = self
                    .watcher
                    .store
                    .event("docker_restart_failed", None, &format!("{e:#}"));
            }
        }
    }
}

/// Human-readable open findings for context packs and `iterm-orchestrator status`.
pub fn describe_panes(panes: &[PaneHistory]) -> Vec<String> {
    panes
        .iter()
        .filter_map(|p| match p.state {
            PaneState::WaitingForUser => Some(format!("{} is waiting for a human answer", p.name)),
            PaneState::Stalled => Some(format!("{} is stalled (no output change)", p.name)),
            PaneState::LowEntropyLoop => Some(format!(
                "{} is producing low-entropy output (loop?)",
                p.name
            )),
            PaneState::IdleAgent if p.completed_at.is_some() => {
                Some(format!("{} finished its work and is idle", p.name))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::builtin_actions;
    use crate::iterm::Session;
    use crate::snapshot::Provider;
    use std::io::Write;

    fn pane(cwd: Option<String>) -> PaneHistory {
        let s = Session {
            id: "P1".into(),
            window: 1,
            tab: 1,
            name: "t (claude)".into(),
            tty: "/dev/ttys9".into(),
            processing: false,
            at_prompt: true,
        };
        let mut p = PaneHistory::new(&s, Utc::now());
        p.provider = Provider::Claude;
        p.cwd = cwd;
        p.completed_at = Some(Utc::now());
        p
    }

    fn session(transcript: Option<String>) -> SessionRecord {
        let mut r = SessionRecord::new("s1", "claude", Some("P1"), "t (claude)", Utc::now());
        r.transcript_path = transcript;
        r
    }

    fn transcript(lines: &[&str]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let mut f = std::fs::File::create(&path).unwrap();
        for l in lines {
            writeln!(
                f,
                r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{l}"}}]}}}}"#
            )
            .unwrap();
        }
        let s = path.to_string_lossy().to_string();
        (dir, s)
    }

    fn by_name(name: &str) -> ActionSpec {
        builtin_actions()
            .into_iter()
            .find(|a| a.name == name)
            .unwrap()
    }

    #[test]
    fn judges_markers() {
        let (_d, t) = transcript(&["merged PR, Closes #3"]);
        assert_eq!(
            judge(
                &by_name("self_improvement"),
                &session(Some(t.clone())),
                Some(&pane(None))
            ),
            Verdict::Unsatisfied
        );
        let (_d2, t2) = transcript(&[
            "wrote specs/results/deferred/T-1.yaml",
            "gh issue create done",
        ]);
        assert_eq!(
            judge(
                &by_name("self_improvement"),
                &session(Some(t2.clone())),
                Some(&pane(None))
            ),
            Verdict::Satisfied
        );
        assert_eq!(
            judge(
                &by_name("tickets_opened"),
                &session(Some(t2)),
                Some(&pane(None))
            ),
            Verdict::Satisfied
        );
        // no transcript: the agent judges it
        assert_eq!(
            judge(
                &by_name("tickets_opened"),
                &session(None),
                Some(&pane(None))
            ),
            Verdict::Unsatisfied
        );
        // closure has no markers and needs no pane
        assert_eq!(
            judge(&by_name("closure"), &session(None), None),
            Verdict::Unsatisfied
        );
        let mut queued = session(None);
        queued.set_action("closure", ActionStatus::Pending, "queued", Utc::now());
        assert_eq!(
            judge(&by_name("closure"), &queued, None),
            Verdict::NotApplicable
        );
    }

    #[test]
    fn repo_scoped_and_once_per_session() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("specs")).unwrap();
        let (_d, t) = transcript(&["done"]);
        let a = by_name("bug_attribution");
        assert_eq!(
            judge(
                &a,
                &session(Some(t.clone())),
                Some(&pane(Some(repo.path().to_string_lossy().into())))
            ),
            Verdict::Unsatisfied
        );
        assert_eq!(
            judge(
                &a,
                &session(Some(t.clone())),
                Some(&pane(Some("/nonexistent".into())))
            ),
            Verdict::NotApplicable
        );
        let mut s = session(Some(t));
        s.set_action("bug_attribution", ActionStatus::Nudged, "x", Utc::now());
        assert_eq!(
            judge(
                &a,
                &s,
                Some(&pane(Some(repo.path().to_string_lossy().into())))
            ),
            Verdict::NotApplicable
        );
    }

    #[test]
    fn triggers_map_signals() {
        assert_eq!(
            trigger_of(&Signal::WorkCompleted {
                pane_id: "A".into()
            })
            .unwrap()
            .0,
            "work_completed"
        );
        assert_eq!(
            trigger_of(&Signal::TurnComplete {
                pane_id: "A".into(),
                turn_secs: None
            })
            .unwrap()
            .0,
            "stop"
        );
        let t = trigger_of(&Signal::SessionInactive {
            session_id: "s".into(),
            pane_id: None,
            reason: "pane closed".into(),
        })
        .unwrap();
        assert_eq!((t.0, t.2.as_deref()), ("session_inactive", Some("s")));
        assert!(trigger_of(&Signal::UserPrompt {
            pane_id: "A".into()
        })
        .is_none());
    }

    #[test]
    fn compaction_requires_idle_long_enough() {
        let mut cfg = Config::default();
        cfg.policy.compact_after_secs = 10;
        let mut p = pane(None);
        p.state = PaneState::IdleAgent;
        p.idle_since = Some(Utc::now() - Duration::seconds(5));
        assert!(compaction_candidates(&cfg, std::slice::from_ref(&p)).is_empty());
        p.idle_since = Some(Utc::now() - Duration::seconds(11));
        assert_eq!(
            compaction_candidates(&cfg, std::slice::from_ref(&p)).len(),
            1
        );
        p.last_user_input = Some(Utc::now());
        assert!(compaction_candidates(&cfg, std::slice::from_ref(&p)).is_empty());
    }
}
