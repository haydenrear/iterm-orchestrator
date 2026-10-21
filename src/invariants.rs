//! Rules the orchestrator keeps true across sessions. Each rule reacts to signals, decides
//! whether the invariant holds from the transcript and screen, and either nudges the pane
//! (typing the configured prompt into an idle agent) or contacts the user.

use chrono::{Duration, Utc};
use std::sync::Arc;

use crate::config::{Config, Intervention};
use crate::contact::Contact;
use crate::hooks::transcript_contains;
use crate::iterm::Iterm;
use crate::snapshot::{PaneHistory, PaneState, Provider};
use crate::watcher::{Signal, Watcher};

const TRANSCRIPT_SCAN_BYTES: u64 = 8 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub invariant: &'static str,
    pub pane_id: String,
    pub pane_name: String,
    pub summary: String,
    /// What to type into the pane to repair it, when nudging is allowed.
    pub repair_prompt: Option<String>,
}

/// Pure decision: given a pane that just completed work, which invariants are violated?
pub fn check_completed_pane(cfg: &Config, p: &PaneHistory) -> Vec<Finding> {
    let inv = &cfg.invariants;
    let mut out = Vec::new();
    let Some(path) = p.transcript_path.as_deref() else {
        // Without a transcript we can only reason from the screen; be conservative.
        return out;
    };
    let has = |markers: &[String]| transcript_contains(path, markers, TRANSCRIPT_SCAN_BYTES);
    let in_tla_repo = p
        .cwd
        .as_ref()
        .map(|c| {
            inv.tla_repo_markers
                .iter()
                .any(|m| std::path::Path::new(c).join(m).exists())
        })
        .unwrap_or(false);

    if inv.self_improvement && !has(&inv.self_improvement_markers) {
        out.push(Finding {
            invariant: "self_improvement",
            pane_id: p.id.clone(),
            pane_name: p.name.clone(),
            summary: "work completed but no self-improvement review in the transcript".into(),
            repair_prompt: Some(cfg.prompts.self_improvement.clone()),
        });
    }
    if inv.tickets_opened && !has(&inv.tickets_opened_markers) {
        out.push(Finding {
            invariant: "tickets_opened",
            pane_id: p.id.clone(),
            pane_name: p.name.clone(),
            summary: "work completed but no ticket was opened".into(),
            repair_prompt: Some(cfg.prompts.tickets_opened.clone()),
        });
    }
    if inv.bug_attribution && in_tla_repo && !has(&inv.bug_attribution_markers) {
        out.push(Finding {
            invariant: "bug_attribution",
            pane_id: p.id.clone(),
            pane_name: p.name.clone(),
            summary: "tla-spec-dev repo closed a ticket without bug attribution rows".into(),
            repair_prompt: Some(cfg.prompts.bug_attribution.clone()),
        });
    }
    out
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
        match sig {
            Signal::WorkCompleted { pane_id } => {
                // Give the agent a moment to finish its own close-out before judging.
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                let pane = self.watcher.registry.read().await.get(&pane_id).cloned();
                if let Some(p) = pane {
                    for f in check_completed_pane(&self.cfg, &p) {
                        self.act(f).await;
                    }
                }
            }
            Signal::StateChanged { pane_id, to, .. } => {
                let pane = self.watcher.registry.read().await.get(&pane_id).cloned();
                let Some(p) = pane else { return };
                match to {
                    PaneState::WaitingForUser => {
                        let _ = self
                            .contact
                            .notify(
                                &format!("waiting:{pane_id}"),
                                &format!("{} needs you", p.name),
                                &crate::snapshot::tail_lines(&p.screen, 6),
                            )
                            .await;
                    }
                    PaneState::Stalled => {
                        let _ = self
                            .contact
                            .notify(&format!("stalled:{pane_id}"), &format!("{} looks stuck", p.name), "No screen change while processing. Consider checking it or restarting the session.")
                            .await;
                    }
                    PaneState::LowEntropyLoop => {
                        let _ = self
                            .contact
                            .notify(
                                &format!("loop:{pane_id}"),
                                &format!("{} may be looping", p.name),
                                &crate::snapshot::tail_lines(&p.screen, 6),
                            )
                            .await;
                    }
                    _ => {}
                }
            }
            Signal::DockerHealth {
                ok,
                consecutive_failures,
            } => self.docker(ok, consecutive_failures).await,
            _ => {}
        }
    }

    async fn act(&self, f: Finding) {
        let store = &self.watcher.store;
        let since = Utc::now() - Duration::hours(6);
        if store
            .invariant_seen(f.invariant, &f.pane_id, "acted", since)
            .unwrap_or(false)
        {
            return;
        }
        let mut outcome = "notified";
        let mut detail = f.summary.clone();
        if self.cfg.policy.intervention == Intervention::Nudge {
            if let Some(prompt) = &f.repair_prompt {
                match self.watcher.safe_write(&f.pane_id, prompt).await {
                    Ok(true) => {
                        outcome = "nudged";
                        detail = format!("typed repair prompt into {}", f.pane_name);
                    }
                    Ok(false) => detail.push_str(" (pane busy; not nudged)"),
                    Err(e) => detail.push_str(&format!(" (nudge failed: {e:#})")),
                }
            }
        }
        let _ = store.log_invariant(f.invariant, Some(&f.pane_id), "acted", &detail);
        let _ = store.event(
            &format!("invariant:{}", f.invariant),
            Some(&f.pane_id),
            &detail,
        );
        let body = format!(
            "{}\n{}\n\nRun: orc nudge {} {}",
            f.summary,
            if outcome == "nudged" {
                "I typed the repair prompt into the pane."
            } else {
                "Nothing was typed; the pane is yours."
            },
            &f.pane_id[..8.min(f.pane_id.len())],
            f.invariant
        );
        let _ = self
            .contact
            .notify(
                &format!("{}:{}", f.invariant, f.pane_id),
                &format!("{}: {}", f.invariant, f.pane_name),
                &body,
            )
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
                            "{} has been idle since completion. Close it with: orc close {}",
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
                .notify(
                    "docker:reboot",
                    "Docker is frozen and restarts failed",
                    "Docker Desktop did not recover after restarting it. Recommend: orc recover mac --yes (saves a relaunch plan and restarts the Mac).",
                )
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

/// Human-readable open findings for the brain's context pack and `orc status`.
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
            _ if p.provider == Provider::Unknown => None,
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iterm::Session;
    use std::io::Write;

    fn pane(transcript: Option<String>, cwd: Option<String>) -> PaneHistory {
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
        p.transcript_path = transcript;
        p.cwd = cwd;
        p.completed_at = Some(Utc::now());
        p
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

    #[test]
    fn flags_missing_review_and_tickets() {
        let cfg = Config::default();
        let (_d, t) = transcript(&["merged PR, Closes #3"]);
        let f = check_completed_pane(&cfg, &pane(Some(t), None));
        let names: Vec<_> = f.iter().map(|x| x.invariant).collect();
        assert_eq!(names, vec!["self_improvement", "tickets_opened"]);
    }

    #[test]
    fn satisfied_when_markers_present() {
        let cfg = Config::default();
        let (_d, t) = transcript(&[
            "wrote specs/results/deferred/T-1.yaml",
            "gh issue create done",
        ]);
        assert!(check_completed_pane(&cfg, &pane(Some(t), None)).is_empty());
    }

    #[test]
    fn bug_attribution_only_in_tla_repo() {
        let cfg = Config::default();
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("specs")).unwrap();
        let (_d, t) = transcript(&["specs/results/deferred/x.yaml written; gh issue create"]);
        let f = check_completed_pane(
            &cfg,
            &pane(Some(t.clone()), Some(repo.path().to_string_lossy().into())),
        );
        assert_eq!(
            f.iter().map(|x| x.invariant).collect::<Vec<_>>(),
            vec!["bug_attribution"]
        );
        assert!(check_completed_pane(&cfg, &pane(Some(t), Some("/nonexistent".into()))).is_empty());
    }

    #[test]
    fn no_transcript_means_no_judgement() {
        assert!(check_completed_pane(&Config::default(), &pane(None, None)).is_empty());
    }

    #[test]
    fn compaction_requires_idle_long_enough() {
        let mut cfg = Config::default();
        cfg.policy.compact_after_secs = 10;
        let mut p = pane(None, None);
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
