//! SQLite ledger: events, pane registry, reminders, invariant outcomes, contact cooldowns,
//! and the relaunch plan used to bring every session back after an iTerm2 or machine restart.

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reminder {
    pub id: i64,
    pub created_at: DateTime<Utc>,
    pub text: String,
    pub due_at: Option<DateTime<Utc>>,
    /// `pane-idle:<id>`, `session-complete:<id>`, `docker-up`, or empty.
    pub condition: Option<String>,
    pub fired_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelaunchEntry {
    pub pane_id: String,
    pub name: String,
    pub provider: String,
    pub cwd: Option<String>,
    pub agent_session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRow {
    pub id: i64,
    pub at: DateTime<Utc>,
    pub kind: String,
    pub pane_id: Option<String>,
    pub detail: String,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS events (
                id INTEGER PRIMARY KEY, at TEXT NOT NULL, kind TEXT NOT NULL,
                pane_id TEXT, detail TEXT NOT NULL DEFAULT '');
            CREATE INDEX IF NOT EXISTS events_at ON events(at);
            CREATE TABLE IF NOT EXISTS panes (
                id TEXT PRIMARY KEY, name TEXT, provider TEXT, cwd TEXT,
                agent_session_id TEXT, transcript_path TEXT, state TEXT,
                first_seen TEXT, last_seen TEXT, closed_at TEXT, summary TEXT);
            CREATE TABLE IF NOT EXISTS reminders (
                id INTEGER PRIMARY KEY, created_at TEXT NOT NULL, text TEXT NOT NULL,
                due_at TEXT, condition TEXT, fired_at TEXT);
            CREATE TABLE IF NOT EXISTS invariant_log (
                id INTEGER PRIMARY KEY, at TEXT NOT NULL, invariant TEXT NOT NULL,
                pane_id TEXT, outcome TEXT NOT NULL, detail TEXT NOT NULL DEFAULT '');
            CREATE TABLE IF NOT EXISTS contact_log (key TEXT PRIMARY KEY, at TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            "#,
        )?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let s = Self {
            conn: Arc::new(Mutex::new(conn)),
        };
        // Reuse the schema by executing the same DDL.
        s.conn.lock().unwrap().execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY, at TEXT NOT NULL, kind TEXT NOT NULL, pane_id TEXT, detail TEXT NOT NULL DEFAULT '');
            CREATE TABLE IF NOT EXISTS panes (id TEXT PRIMARY KEY, name TEXT, provider TEXT, cwd TEXT, agent_session_id TEXT, transcript_path TEXT, state TEXT, first_seen TEXT, last_seen TEXT, closed_at TEXT, summary TEXT);
            CREATE TABLE IF NOT EXISTS reminders (id INTEGER PRIMARY KEY, created_at TEXT NOT NULL, text TEXT NOT NULL, due_at TEXT, condition TEXT, fired_at TEXT);
            CREATE TABLE IF NOT EXISTS invariant_log (id INTEGER PRIMARY KEY, at TEXT NOT NULL, invariant TEXT NOT NULL, pane_id TEXT, outcome TEXT NOT NULL, detail TEXT NOT NULL DEFAULT '');
            CREATE TABLE IF NOT EXISTS contact_log (key TEXT PRIMARY KEY, at TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            "#,
        )?;
        Ok(s)
    }

    pub fn event(&self, kind: &str, pane_id: Option<&str>, detail: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO events(at, kind, pane_id, detail) VALUES (?1, ?2, ?3, ?4)",
            params![Utc::now().to_rfc3339(), kind, pane_id, detail],
        )?;
        Ok(())
    }

    pub fn recent_events(&self, limit: usize) -> Result<Vec<EventRow>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT id, at, kind, pane_id, detail FROM events ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = st
            .query_map(params![limit as i64], |r| {
                Ok(EventRow {
                    id: r.get(0)?,
                    at: parse_ts(r.get::<_, String>(1)?),
                    kind: r.get(2)?,
                    pane_id: r.get(3)?,
                    detail: r.get(4)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_pane(&self, p: &crate::snapshot::PaneHistory) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            r#"INSERT INTO panes(id, name, provider, cwd, agent_session_id, transcript_path, state, first_seen, last_seen)
               VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
               ON CONFLICT(id) DO UPDATE SET name=excluded.name, provider=excluded.provider,
                 cwd=COALESCE(excluded.cwd, panes.cwd),
                 agent_session_id=COALESCE(excluded.agent_session_id, panes.agent_session_id),
                 transcript_path=COALESCE(excluded.transcript_path, panes.transcript_path),
                 state=excluded.state, last_seen=excluded.last_seen, closed_at=NULL"#,
            params![
                p.id,
                p.name,
                p.provider.as_str(),
                p.cwd,
                p.agent_session_id,
                p.transcript_path,
                p.state.as_str(),
                p.first_seen.to_rfc3339(),
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn close_pane(&self, id: &str, summary: Option<&str>) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE panes SET closed_at=?2, summary=COALESCE(?3, summary) WHERE id=?1",
            params![id, Utc::now().to_rfc3339(), summary],
        )?;
        Ok(())
    }

    pub fn add_reminder(
        &self,
        text: &str,
        due_at: Option<DateTime<Utc>>,
        condition: Option<&str>,
    ) -> Result<i64> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO reminders(created_at, text, due_at, condition) VALUES (?1, ?2, ?3, ?4)",
            params![
                Utc::now().to_rfc3339(),
                text,
                due_at.map(|d| d.to_rfc3339()),
                condition
            ],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn pending_reminders(&self) -> Result<Vec<Reminder>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT id, created_at, text, due_at, condition, fired_at FROM reminders WHERE fired_at IS NULL ORDER BY id",
        )?;
        let rows = st
            .query_map([], |r| {
                Ok(Reminder {
                    id: r.get(0)?,
                    created_at: parse_ts(r.get::<_, String>(1)?),
                    text: r.get(2)?,
                    due_at: r.get::<_, Option<String>>(3)?.map(parse_ts),
                    condition: r.get(4)?,
                    fired_at: None,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mark_fired(&self, id: i64) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE reminders SET fired_at=?2 WHERE id=?1",
            params![id, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn delete_reminder(&self, id: i64) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        Ok(c.execute("DELETE FROM reminders WHERE id=?1", params![id])? > 0)
    }

    pub fn log_invariant(
        &self,
        invariant: &str,
        pane_id: Option<&str>,
        outcome: &str,
        detail: &str,
    ) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO invariant_log(at, invariant, pane_id, outcome, detail) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![Utc::now().to_rfc3339(), invariant, pane_id, outcome, detail],
        )?;
        Ok(())
    }

    /// Has this invariant already produced `outcome` for this pane since `since`?
    pub fn invariant_seen(
        &self,
        invariant: &str,
        pane_id: &str,
        outcome: &str,
        since: DateTime<Utc>,
    ) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        let n: i64 = c.query_row(
            "SELECT COUNT(*) FROM invariant_log WHERE invariant=?1 AND pane_id=?2 AND outcome=?3 AND at>=?4",
            params![invariant, pane_id, outcome, since.to_rfc3339()],
            |r| r.get(0),
        )?;
        Ok(n > 0)
    }

    /// Returns true (and records now) if `key` has not been contacted within `cooldown_secs`.
    pub fn contact_allowed(&self, key: &str, cooldown_secs: i64) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        let last: Option<String> = c
            .query_row(
                "SELECT at FROM contact_log WHERE key=?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(last) = last {
            if (Utc::now() - parse_ts(last)).num_seconds() < cooldown_secs {
                return Ok(false);
            }
        }
        c.execute(
            "INSERT INTO contact_log(key, at) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET at=excluded.at",
            params![key, Utc::now().to_rfc3339()],
        )?;
        Ok(true)
    }

    pub fn set_kv(&self, key: &str, value: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO kv(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_kv(&self, key: &str) -> Result<Option<String>> {
        let c = self.conn.lock().unwrap();
        Ok(
            c.query_row("SELECT value FROM kv WHERE key=?1", params![key], |r| {
                r.get(0)
            })
            .optional()?,
        )
    }

    pub fn del_kv(&self, key: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute("DELETE FROM kv WHERE key=?1", params![key])?;
        Ok(())
    }

    pub fn save_relaunch_plan(&self, plan: &[RelaunchEntry]) -> Result<()> {
        self.set_kv("relaunch_plan", &serde_json::to_string(plan)?)
    }

    pub fn take_relaunch_plan(&self) -> Result<Option<Vec<RelaunchEntry>>> {
        let Some(raw) = self.get_kv("relaunch_plan")? else {
            return Ok(None);
        };
        self.del_kv("relaunch_plan")?;
        Ok(Some(serde_json::from_str(&raw)?))
    }
}

fn parse_ts(s: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reminders_round_trip() {
        let s = Store::open_in_memory().unwrap();
        let id = s
            .add_reminder("call bob", None, Some("pane-idle:X"))
            .unwrap();
        assert_eq!(s.pending_reminders().unwrap().len(), 1);
        s.mark_fired(id).unwrap();
        assert!(s.pending_reminders().unwrap().is_empty());
    }

    #[test]
    fn contact_cooldown() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.contact_allowed("k", 60).unwrap());
        assert!(!s.contact_allowed("k", 60).unwrap());
        assert!(s.contact_allowed("k", 0).unwrap());
    }

    #[test]
    fn relaunch_plan_is_taken_once() {
        let s = Store::open_in_memory().unwrap();
        s.save_relaunch_plan(&[RelaunchEntry {
            pane_id: "A".into(),
            name: "n".into(),
            provider: "claude".into(),
            cwd: Some("/x".into()),
            agent_session_id: Some("s".into()),
        }])
        .unwrap();
        assert_eq!(s.take_relaunch_plan().unwrap().unwrap().len(), 1);
        assert!(s.take_relaunch_plan().unwrap().is_none());
    }
}
