//! The agenda: the deterministic list of things the always-on agent must look at, computed from
//! the session and project books. The daemon decides *what is open*; the agent decides *what to
//! do about it*.

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use crate::project::Projects;
use crate::session::{ActionStatus, Decision, SessionState, Sessions};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AgendaItem {
    /// `inactive_session`, `harvest`, `action`, `project_review`, `register_project`.
    pub kind: String,
    pub session: Option<String>,
    pub project: Option<String>,
    pub title: String,
    pub detail: String,
    /// The tools that resolve it.
    pub resolve_with: Vec<String>,
}

/// A `keep` decision quiets an inactive session for this long before it is raised again.
pub const KEEP_QUIET_DAYS: i64 = 3;

pub fn compute(sessions: &Sessions, projects: &Projects, now: DateTime<Utc>) -> Vec<AgendaItem> {
    let mut out = Vec::new();
    let pname = |key: &Option<String>| {
        key.as_ref()
            .and_then(|k| projects.map.get(k))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "(no project)".into())
    };
    for r in sessions.sorted() {
        let label = format!("{} [{}]", r.name, pname(&r.project));
        if r.state == SessionState::Inactive {
            let kept_recently = r
                .closure
                .as_ref()
                .map(|c| {
                    c.decision == Decision::Keep && now - c.at < Duration::days(KEEP_QUIET_DAYS)
                })
                .unwrap_or(false);
            if !kept_recently {
                let asked = r
                    .actions
                    .get("closure")
                    .filter(|a| a.status != ActionStatus::Pending)
                    .map(|a| format!("; asked {} ({})", a.at.format("%Y-%m-%d %H:%M"), a.detail))
                    .unwrap_or_default();
                out.push(AgendaItem {
                    kind: "inactive_session".into(),
                    session: Some(r.id.clone()),
                    project: r.project.clone(),
                    title: format!("{label} is inactive"),
                    detail: format!(
                        "reason: {}; last seen {}; cwd {}{}",
                        r.inactive_reason.as_deref().unwrap_or("?"),
                        r.last_seen.format("%Y-%m-%d %H:%M"),
                        r.cwd.as_deref().unwrap_or("?"),
                        asked
                    ),
                    resolve_with: vec![
                        "reopen_session".into(),
                        "decide_session".into(),
                        "notify".into(),
                    ],
                });
            }
        }
        if r.harvest_pending() {
            out.push(AgendaItem {
                kind: "harvest".into(),
                session: Some(r.id.clone()),
                project: r.project.clone(),
                title: format!("harvest self-improvement findings from {label}"),
                detail: format!(
                    "closed {}",
                    r.closed_at
                        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                        .unwrap_or_default()
                ),
                resolve_with: vec!["query_session".into(), "record_harvest".into()],
            });
        }
        for (name, a) in &r.actions {
            if a.status == ActionStatus::Pending && name != "closure" {
                out.push(AgendaItem {
                    kind: "action".into(),
                    session: Some(r.id.clone()),
                    project: r.project.clone(),
                    title: format!("{name} on {label}"),
                    detail: a.detail.clone(),
                    resolve_with: vec![
                        "read_transcript".into(),
                        "set_session_action".into(),
                        "nudge".into(),
                    ],
                });
            }
        }
    }
    let week = now - Duration::days(7);
    for p in projects.sorted() {
        let ss: Vec<_> = sessions
            .map
            .values()
            .filter(|r| r.project.as_deref() == Some(p.key.as_str()))
            .collect();
        if p.registered {
            let since = p.self_improvement.last_review_at;
            let fresh = ss
                .iter()
                .filter(|r| since.map(|t| r.last_seen > t).unwrap_or(true))
                .count();
            if fresh > 0 {
                out.push(AgendaItem {
                    kind: "project_review".into(),
                    session: None,
                    project: Some(p.key.clone()),
                    title: format!("{} has {fresh} session(s) since its last review", p.name),
                    detail: format!(
                        "last review {}; runs nightly",
                        since
                            .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
                            .unwrap_or_else(|| "never".into())
                    ),
                    resolve_with: vec!["project_transcripts".into(), "open_issue".into()],
                });
            }
        } else {
            let recent = ss.iter().filter(|r| r.last_seen > week).count();
            if recent >= 2 {
                out.push(AgendaItem {
                    kind: "register_project".into(),
                    session: None,
                    project: Some(p.key.clone()),
                    title: format!(
                        "{} is active ({recent} sessions this week) but not registered",
                        p.name
                    ),
                    detail: "registered projects get the nightly review; suggest it to the user"
                        .into(),
                    resolve_with: vec!["register_project".into()],
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{GitInfo, GithubRef};

    #[test]
    fn agenda_lists_inactive_harvest_actions_and_projects() {
        let d = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let mut ss = Sessions::load(&d.path().join("s")).unwrap();
        let mut ps = Projects::load(&d.path().join("p")).unwrap();
        let key = ps.upsert(
            &GitInfo {
                toplevel: "/r/a".into(),
                main_root: "/r/a".into(),
                branch: None,
                remote: None,
            },
            Some(GithubRef {
                owner: "o".into(),
                name: "a".into(),
                id: None,
            }),
            now,
        );
        for id in ["s1", "s2", "s3"] {
            let r = ss.get_or_create(id, "claude", Some(id), id, now);
            r.project = Some(key.clone());
            r.transition(SessionState::Active, "prompt", now);
        }
        ss.map.get_mut("s1").unwrap().deactivate("pane closed", now);
        let s2 = ss.map.get_mut("s2").unwrap();
        s2.deactivate("pane closed", now);
        s2.decide(Decision::CloseRequest, "", now);
        ss.map.get_mut("s3").unwrap().set_action(
            "tickets_opened",
            ActionStatus::Pending,
            "markers absent",
            now,
        );

        let kinds = |v: &[AgendaItem]| v.iter().map(|i| i.kind.clone()).collect::<Vec<_>>();
        let a = compute(&ss, &ps, now);
        assert!(kinds(&a).contains(&"inactive_session".to_string()));
        assert!(kinds(&a).contains(&"harvest".to_string()));
        assert!(kinds(&a).contains(&"action".to_string()));
        assert!(kinds(&a).contains(&"register_project".to_string()));
        assert_eq!(a.iter().filter(|i| i.kind == "inactive_session").count(), 1);

        // keep quiets the inactive session; registering swaps the suggestion for a review
        ss.map
            .get_mut("s1")
            .unwrap()
            .decide(Decision::Keep, "", now);
        ss.map.get_mut("s2").unwrap().harvest = Some(crate::session::Harvest {
            at: now,
            detail: "x".into(),
        });
        ps.map.get_mut(&key).unwrap().registered = true;
        let b = compute(&ss, &ps, now);
        assert_eq!(
            kinds(&b),
            vec!["action".to_string(), "project_review".to_string()]
        );
        ps.map
            .get_mut(&key)
            .unwrap()
            .self_improvement
            .last_review_at = Some(now + Duration::seconds(1));
        assert_eq!(kinds(&compute(&ss, &ps, now)), vec!["action".to_string()]);
    }
}
