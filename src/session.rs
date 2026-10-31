//! Per-session state machine, persisted as `~/.iterm-orchestrator/sessions/<id>.json`.
//!
//! ```text
//! discovered -> active <-> stopped -> completed
//!                 ^                       |
//!                 +-----------------------+            (user keeps going)
//! any live state -> inactive   pane closed, agent exited, or pane missing after a restart
//! inactive -> active           reopened (by the user or the orchestrator)
//! inactive -> closed           only by a closure decision (the user, via the agent or the CLI)
//! closed -> active             the same session resumed later
//! ```
//! A record is keyed by the agent's own session id when a hook has revealed it, else by
//! `pane:<iTerm pane id>` until it does. Each record links to its project (deduped by GitHub
//! repository) and worktree; see `project.rs`.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionState {
    Discovered,
    Active,
    Stopped,
    Completed,
    Inactive,
    Closed,
}

impl SessionState {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionState::Discovered => "discovered",
            SessionState::Active => "active",
            SessionState::Stopped => "stopped",
            SessionState::Completed => "completed",
            SessionState::Inactive => "inactive",
            SessionState::Closed => "closed",
        }
    }

    pub fn can_go(self, to: SessionState) -> bool {
        use SessionState::*;
        match (self, to) {
            (a, b) if a == b => false,
            (Closed, Active) | (Closed, Discovered) => true,
            (Closed, _) => false,
            (_, Closed) => true,
            (_, Inactive) => true,
            (Inactive, Active) => true,
            (Inactive, _) => false,
            (Discovered, _) => true,
            (Active, Stopped) | (Active, Completed) => true,
            (Stopped, Active) | (Stopped, Completed) => true,
            (Completed, Active) => true,
            _ => false,
        }
    }

    /// The session still has (or should have) a live pane.
    pub fn is_live(self) -> bool {
        !matches!(self, SessionState::Inactive | SessionState::Closed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Pending,
    Satisfied,
    Nudged,
    Notified,
    Agent,
    Done,
    Skipped,
}

impl ActionStatus {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "pending" => Self::Pending,
            "satisfied" => Self::Satisfied,
            "nudged" => Self::Nudged,
            "notified" => Self::Notified,
            "agent" => Self::Agent,
            "done" => Self::Done,
            "skipped" => Self::Skipped,
            _ => return None,
        })
    }
    /// The orchestrator already acted on it; do not act again for this session.
    pub fn is_acted(self) -> bool {
        matches!(
            self,
            Self::Nudged
                | Self::Notified
                | Self::Agent
                | Self::Done
                | Self::Skipped
                | Self::Satisfied
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionRecord {
    pub status: ActionStatus,
    pub at: DateTime<Utc>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Transition {
    pub at: DateTime<Utc>,
    pub from: SessionState,
    pub to: SessionState,
    pub why: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Restart {
    pub at: DateTime<Utc>,
    pub target: String,
    pub detail: String,
}

/// The user's answer to "are you closing this session?".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Closing it; ask the session for its self-improvement findings first.
    CloseRequest,
    /// Closing it; no self-improvement harvest.
    CloseSkip,
    /// Not closing: the user will come back to it.
    Keep,
}

impl Decision {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "close_request" | "close" => Self::CloseRequest,
            "close_skip" => Self::CloseSkip,
            "keep" => Self::Keep,
            _ => return None,
        })
    }
    pub fn closes(self) -> bool {
        matches!(self, Self::CloseRequest | Self::CloseSkip)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Closure {
    pub at: DateTime<Utc>,
    pub decision: Decision,
    #[serde(default)]
    pub note: String,
}

/// Self-improvement findings collected from a session (at most once per session).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Harvest {
    pub at: DateTime<Utc>,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionRecord {
    pub id: String,
    pub provider: String,
    pub pane_id: Option<String>,
    pub name: String,
    pub cwd: Option<String>,
    pub transcript_path: Option<String>,
    pub state: SessionState,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    /// Every `Stop` hook (turn complete) the orchestrator saw.
    pub stops: Vec<DateTime<Utc>>,
    pub user_prompts: u32,
    pub completed_at: Option<DateTime<Utc>>,
    pub closed_at: Option<DateTime<Utc>>,
    pub last_message: Option<String>,
    pub actions: BTreeMap<String, ActionRecord>,
    pub restarts: Vec<Restart>,
    pub history: Vec<Transition>,
    /// Project key (see `project.rs`); worktrees are subsumed into their project.
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub inactive_reason: Option<String>,
    #[serde(default)]
    pub closure: Option<Closure>,
    #[serde(default)]
    pub harvest: Option<Harvest>,
}

impl SessionRecord {
    pub fn new(
        id: &str,
        provider: &str,
        pane_id: Option<&str>,
        name: &str,
        now: DateTime<Utc>,
    ) -> Self {
        Self {
            id: id.into(),
            provider: provider.into(),
            pane_id: pane_id.map(String::from),
            name: name.into(),
            cwd: None,
            transcript_path: None,
            state: SessionState::Discovered,
            first_seen: now,
            last_seen: now,
            stops: vec![],
            user_prompts: 0,
            completed_at: None,
            closed_at: None,
            last_message: None,
            actions: BTreeMap::new(),
            restarts: vec![],
            history: vec![],
            project: None,
            worktree: None,
            branch: None,
            inactive_reason: None,
            closure: None,
            harvest: None,
        }
    }

    /// Move to `to` if the machine allows it. Returns whether the state changed.
    pub fn transition(&mut self, to: SessionState, why: &str, now: DateTime<Utc>) -> bool {
        if !self.state.can_go(to) {
            return false;
        }
        self.history.push(Transition {
            at: now,
            from: self.state,
            to,
            why: why.into(),
        });
        if self.history.len() > 200 {
            self.history.drain(..self.history.len() - 200);
        }
        self.state = to;
        self.last_seen = now;
        match to {
            SessionState::Completed => self.completed_at = Some(now),
            SessionState::Closed => self.closed_at = Some(now),
            SessionState::Active => {
                self.closed_at = None;
                self.inactive_reason = None;
                if self.closure.as_ref().map(|c| c.decision) != Some(Decision::Keep) {
                    self.closure = None;
                }
            }
            _ => {}
        }
        true
    }

    pub fn note_stop(&mut self, now: DateTime<Utc>, message: Option<String>) {
        self.stops.push(now);
        if self.stops.len() > 500 {
            self.stops.drain(..self.stops.len() - 500);
        }
        if message.is_some() {
            self.last_message = message;
        }
        self.transition(SessionState::Stopped, "stop hook", now);
    }

    pub fn note_prompt(&mut self, now: DateTime<Utc>) {
        self.user_prompts += 1;
        self.transition(SessionState::Active, "user prompt", now);
    }

    pub fn set_action(
        &mut self,
        name: &str,
        status: ActionStatus,
        detail: &str,
        now: DateTime<Utc>,
    ) {
        self.actions.insert(
            name.into(),
            ActionRecord {
                status,
                at: now,
                detail: detail.into(),
            },
        );
        self.last_seen = now;
    }

    /// The session lost its pane or its agent. Only a closure decision closes it.
    pub fn deactivate(&mut self, reason: &str, now: DateTime<Utc>) -> bool {
        if !self.state.is_live() {
            return false;
        }
        self.inactive_reason = Some(reason.into());
        self.transition(SessionState::Inactive, reason, now)
    }

    /// Record the user's closure decision. Closing decisions move the session to closed.
    pub fn decide(&mut self, decision: Decision, note: &str, now: DateTime<Utc>) {
        self.closure = Some(Closure {
            at: now,
            decision,
            note: note.into(),
        });
        if decision.closes() {
            self.transition(
                SessionState::Closed,
                &format!("closure decision {decision:?}"),
                now,
            );
        }
        self.last_seen = now;
    }

    /// Harvest wanted and not yet done.
    pub fn harvest_pending(&self) -> bool {
        self.closure.as_ref().map(|c| c.decision) == Some(Decision::CloseRequest)
            && self.harvest.is_none()
    }

    pub fn pending_actions(&self) -> Vec<&str> {
        self.actions
            .iter()
            .filter(|(_, a)| a.status == ActionStatus::Pending)
            .map(|(n, _)| n.as_str())
            .collect()
    }

    pub fn note_restart(&mut self, target: &str, detail: &str, now: DateTime<Utc>) {
        self.restarts.push(Restart {
            at: now,
            target: target.into(),
            detail: detail.into(),
        });
    }

    pub fn file_name(&self) -> String {
        format!("{}.json", self.id.replace(['/', ':'], "_"))
    }
}

#[allow(dead_code)]
fn status_str(s: ActionStatus) -> &'static str {
    match s {
        ActionStatus::Pending => "pending",
        ActionStatus::Satisfied => "satisfied",
        ActionStatus::Nudged => "nudged",
        ActionStatus::Notified => "notified",
        ActionStatus::Agent => "agent",
        ActionStatus::Done => "done",
        ActionStatus::Skipped => "skipped",
    }
}

/// All session records, in memory, mirrored to JSON files.
#[derive(Debug, Default)]
pub struct Sessions {
    dir: PathBuf,
    pub map: HashMap<String, SessionRecord>,
}

pub fn pane_key(pane_id: &str) -> String {
    format!("pane:{pane_id}")
}

impl Sessions {
    pub fn load(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let mut map = HashMap::new();
        for e in std::fs::read_dir(dir)?.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            match std::fs::read_to_string(&p)
                .map_err(anyhow::Error::from)
                .and_then(|t| serde_json::from_str::<SessionRecord>(&t).map_err(Into::into))
            {
                Ok(r) => {
                    map.insert(r.id.clone(), r);
                }
                Err(err) => tracing::warn!("skip session file {}: {err:#}", p.display()),
            }
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            map,
        })
    }

    pub fn save(&self, id: &str) -> Result<()> {
        let Some(r) = self.map.get(id) else {
            return Ok(());
        };
        let path = self.dir.join(r.file_name());
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(r)?)
            .with_context(|| format!("write {}", tmp.display()))?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    pub fn get_or_create(
        &mut self,
        id: &str,
        provider: &str,
        pane_id: Option<&str>,
        name: &str,
        now: DateTime<Utc>,
    ) -> &mut SessionRecord {
        self.map
            .entry(id.to_string())
            .or_insert_with(|| SessionRecord::new(id, provider, pane_id, name, now))
    }

    /// A hook revealed the real session id for a pane: fold the provisional `pane:<id>` record in.
    pub fn bind(&mut self, pane_id: &str, session_id: &str, now: DateTime<Utc>) -> String {
        let pk = pane_key(pane_id);
        if pk == session_id {
            return pk;
        }
        if let Some(mut prov) = self.map.remove(&pk) {
            let _ = std::fs::remove_file(self.dir.join(prov.file_name()));
            match self.map.get_mut(session_id) {
                Some(real) => {
                    real.pane_id = Some(pane_id.into());
                    real.last_seen = now;
                    if !real.state.is_live() {
                        real.pane_id = Some(pane_id.into());
                        real.transition(SessionState::Active, "pane re-bound", now);
                    }
                }
                None => {
                    prov.id = session_id.into();
                    prov.history.push(Transition {
                        at: now,
                        from: prov.state,
                        to: prov.state,
                        why: format!("bound {pk} -> {session_id}"),
                    });
                    self.map.insert(session_id.into(), prov);
                }
            }
        } else if let Some(real) = self.map.get_mut(session_id) {
            real.pane_id = Some(pane_id.into());
        }
        session_id.to_string()
    }

    pub fn by_pane(&self, pane_id: &str) -> Option<&SessionRecord> {
        self.map
            .values()
            .filter(|r| r.pane_id.as_deref() == Some(pane_id) && r.state.is_live())
            .max_by_key(|r| r.last_seen)
    }

    pub fn by_pane_mut(&mut self, pane_id: &str) -> Option<&mut SessionRecord> {
        let id = self.by_pane(pane_id)?.id.clone();
        self.map.get_mut(&id)
    }

    pub fn sorted(&self) -> Vec<&SessionRecord> {
        let mut v: Vec<_> = self.map.values().collect();
        v.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_allows_the_happy_path_and_refuses_nonsense() {
        let now = Utc::now();
        let mut r = SessionRecord::new("s1", "claude", Some("P"), "n", now);
        assert!(r.transition(SessionState::Active, "prompt", now));
        r.note_stop(now, Some("done".into()));
        assert_eq!(r.state, SessionState::Stopped);
        assert!(r.transition(SessionState::Completed, "pattern", now));
        assert!(r.completed_at.is_some());
        r.set_action("self_improvement", ActionStatus::Pending, "queued", now);
        assert_eq!(r.pending_actions(), vec!["self_improvement"]);
        assert!(!r.transition(SessionState::Discovered, "no", now));
        assert!(r.deactivate("pane closed", now));
        assert_eq!(r.state, SessionState::Inactive);
        assert!(!r.transition(SessionState::Stopped, "no", now));
        assert!(!r.deactivate("again", now));
        r.decide(Decision::CloseRequest, "", now);
        assert_eq!(r.state, SessionState::Closed);
        assert!(r.harvest_pending());
        assert!(r.transition(SessionState::Active, "resumed", now));
        assert!(r.closure.is_none() && r.inactive_reason.is_none());
        assert_eq!(r.history.len(), 6);
    }

    #[test]
    fn keep_survives_reopen_and_does_not_close() {
        let now = Utc::now();
        let mut r = SessionRecord::new("s1", "claude", Some("P"), "n", now);
        r.transition(SessionState::Active, "prompt", now);
        r.deactivate("pane closed", now);
        r.decide(Decision::Keep, "back tomorrow", now);
        assert_eq!(r.state, SessionState::Inactive);
        assert!(!r.harvest_pending());
        r.transition(SessionState::Active, "reopened", now);
        assert_eq!(r.closure.as_ref().unwrap().decision, Decision::Keep);
    }

    #[test]
    fn sessions_bind_and_persist() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        let mut s = Sessions::load(dir.path()).unwrap();
        s.get_or_create(&pane_key("P1"), "claude", Some("P1"), "task", now)
            .note_prompt(now);
        s.save(&pane_key("P1")).unwrap();
        let id = s.bind("P1", "real-id", now);
        assert_eq!(id, "real-id");
        assert!(!s.map.contains_key(&pane_key("P1")));
        assert_eq!(s.by_pane("P1").unwrap().user_prompts, 1);
        s.save("real-id").unwrap();
        let again = Sessions::load(dir.path()).unwrap();
        assert_eq!(again.map.len(), 1);
        assert_eq!(again.map["real-id"].state, SessionState::Active);
        assert!(!dir.path().join("pane_P1.json").exists());
    }
}
