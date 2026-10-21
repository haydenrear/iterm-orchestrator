//! Reminders the user leaves with the orchestrator instead of polluting an agent's context.
//! A reminder fires at a time, or when a condition on the terminals becomes true.

use chrono::Utc;

use crate::contact::Contact;
use crate::iterm::Iterm;
use crate::snapshot::{PaneHistory, PaneState};
use crate::state::Reminder;
use crate::watcher::Watcher;

/// Pure: does `condition` hold given the current panes (and docker state)?
pub fn condition_met(condition: &str, panes: &[PaneHistory], docker_ok: bool) -> bool {
    let (kind, arg) = condition.split_once(':').unwrap_or((condition, ""));
    let find = |needle: &str| {
        panes.iter().find(|p| {
            p.id.starts_with(&needle.to_uppercase())
                || p.name.to_lowercase().contains(&needle.to_lowercase())
        })
    };
    match kind {
        "pane-idle" => find(arg)
            .map(|p| matches!(p.state, PaneState::IdleAgent | PaneState::IdleShell))
            .unwrap_or(false),
        "session-complete" => find(arg).map(|p| p.completed_at.is_some()).unwrap_or(false),
        "pane-closed" => find(arg).is_none(),
        "all-idle" => panes
            .iter()
            .filter(|p| p.provider.is_agent())
            .all(|p| matches!(p.state, PaneState::IdleAgent)),
        "docker-up" => docker_ok,
        _ => false,
    }
}

pub fn due(r: &Reminder, panes: &[PaneHistory], docker_ok: bool) -> bool {
    let now = Utc::now();
    let time_ok = r.due_at.map(|d| d <= now).unwrap_or(true);
    let cond_ok = r
        .condition
        .as_deref()
        .map(|c| condition_met(c, panes, docker_ok))
        .unwrap_or(true);
    time_ok && cond_ok && (r.due_at.is_some() || r.condition.is_some())
}

pub async fn run<I: Iterm + Clone + 'static>(watcher: Watcher<I>, contact: Contact) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
    loop {
        tick.tick().await;
        let pending = match watcher.store.pending_reminders() {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("reminders: {e:#}");
                continue;
            }
        };
        if pending.is_empty() {
            continue;
        }
        let panes = watcher.panes().await;
        let needs_docker = pending
            .iter()
            .any(|r| r.condition.as_deref() == Some("docker-up"));
        let docker = if needs_docker {
            crate::recovery::docker_ok(watcher.cfg.docker.timeout_secs).await
        } else {
            false
        };
        for r in pending {
            if !due(&r, &panes, docker) {
                continue;
            }
            match contact.send_now("Reminder", &r.text).await {
                Ok(ch) => {
                    let _ = watcher.store.mark_fired(r.id);
                    let _ = watcher.store.event(
                        "reminder_fired",
                        None,
                        &format!("{} via {ch}", r.text),
                    );
                }
                Err(e) => tracing::warn!("reminder {} not delivered: {e:#}", r.id),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iterm::Session;
    use crate::snapshot::Provider;

    fn pane(id: &str, name: &str, state: PaneState) -> PaneHistory {
        let s = Session {
            id: id.into(),
            window: 1,
            tab: 1,
            name: name.into(),
            tty: String::new(),
            processing: false,
            at_prompt: true,
        };
        let mut p = PaneHistory::new(&s, Utc::now());
        p.provider = Provider::Claude;
        p.state = state;
        p
    }

    #[test]
    fn conditions() {
        let panes = vec![
            pane("ABCDEF", "epic 1 (claude)", PaneState::IdleAgent),
            pane("ZZZ", "spec (codex)", PaneState::Working),
        ];
        assert!(condition_met("pane-idle:abc", &panes, false));
        assert!(condition_met("pane-idle:epic 1", &panes, false));
        assert!(!condition_met("pane-idle:spec", &panes, false));
        assert!(!condition_met("all-idle", &panes, false));
        assert!(condition_met("pane-closed:nope", &panes, false));
        assert!(condition_met("docker-up", &panes, true));
        assert!(!condition_met("garbage", &panes, true));
    }

    #[test]
    fn due_logic() {
        let base = Reminder {
            id: 1,
            created_at: Utc::now(),
            text: "x".into(),
            due_at: None,
            condition: None,
            fired_at: None,
        };
        assert!(
            !due(&base, &[], false),
            "a reminder with neither time nor condition never fires"
        );
        let timed = Reminder {
            due_at: Some(Utc::now() - chrono::Duration::seconds(1)),
            ..base.clone()
        };
        assert!(due(&timed, &[], false));
        let future = Reminder {
            due_at: Some(Utc::now() + chrono::Duration::hours(1)),
            ..base.clone()
        };
        assert!(!due(&future, &[], false));
        let cond = Reminder {
            condition: Some("docker-up".into()),
            ..base
        };
        assert!(due(&cond, &[], true));
        assert!(!due(&cond, &[], false));
    }
}
