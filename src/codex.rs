//! Codex, first class. Codex's TUI is a client of its app-server daemon, so the tab's process
//! does not hold the rollout open and plugin hooks need per-hook trust; instead the daemon reads
//! what Codex itself records:
//!
//! - the thread index, `~/.codex/state_<n>.sqlite` `threads` (id, rollout path, cwd, title, first
//!   user message, git branch, created/updated): every Codex conversation, including ones in the
//!   desktop or IDE app that have no tab;
//! - the rollout of the thread a tab is showing (`~/.codex/sessions/.../rollout-*-<id>.jsonl`),
//!   tailed: a user turn becomes `UserPromptSubmit`, a finished or aborted turn becomes `Stop`.
//!
//! A tab is matched to a thread by cwd, then by the tab's process start time against the thread's
//! creation (a tab that started the thread), else by recent activity. A binding moves when the tab
//! runs a new Codex process, or when the tab is working, its thread is between turns and still,
//! and another candidate in the same cwd is moving (`/resume`, which Codex refuses mid-turn).
//!
//! Codex hooks run inside the shared app-server, so the `ITERM_SESSION_ID` they carry is the tab
//! that started the app-server, not the tab showing the thread: a hook never binds a tab. The
//! watcher routes it by thread id to the tab bound here (`pane_of`).
//! Without a state database (older Codex, the test container without one) rollouts are found by
//! walking `sessions/` and reading their `session_meta`.
//!
//! The watcher's [`Tracker`] reads only while a Codex tab is open, only the homes those tabs
//! need, and reopens a state db only after its stat (db + WAL) changed; reads go through
//! `readonly_shm`, so an idle home is not written to (#32). The on-demand
//! readers (`project_transcripts`, `agent::read_dirs`, `doctor`) still list every tracked home.

use chrono::{DateTime, TimeZone, Utc};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CodexThread {
    pub id: String,
    pub rollout_path: String,
    pub cwd: String,
    pub title: String,
    pub first_user_message: String,
    pub git_branch: Option<String>,
    pub source: String,
    pub created: DateTime<Utc>,
    pub updated: DateTime<Utc>,
}

pub fn codex_home() -> PathBuf {
    std::env::var("ITERM_ORCHESTRATOR_CODEX_HOME")
        .or_else(|_| std::env::var("CODEX_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| dirs::home_dir().unwrap_or_default().join(".codex"))
}

/// Every Codex home worth reading: the default one first, then `<dir>/.codex` for each of `dirs`
/// that holds sessions (an agent started with `skill-manager exec --home <worktree>/.skill-manager`
/// runs with `CODEX_HOME=<worktree>/.codex`), then the home of each running Codex process.
pub fn codex_homes(dirs: &[String]) -> Vec<PathBuf> {
    homes_from(codex_home(), dirs, running_homes())
}

/// Tracked project roots and worktrees.
pub fn tracked_dirs() -> Vec<String> {
    crate::project::Projects::load(&crate::config::Config::projects_dir())
        .map(|b| b.map.values().flat_map(|p| p.paths()).collect())
        .unwrap_or_default()
}

pub(crate) fn homes_from(default: PathBuf, dirs: &[String], running: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut out = vec![default];
    let local = dirs
        .iter()
        .map(|d| Path::new(d).join(".codex"))
        .filter(|h| h.join("sessions").is_dir());
    for h in local.chain(running) {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// Homes of running Codex processes, from their executables
/// (`<home>/packages/app-server-daemon/.../bin/codex app-server`). One `ps`, no environment reads.
fn running_homes() -> Vec<PathBuf> {
    crate::throttle::spawn_slot_blocking();
    running_homes_now()
}

/// [`running_homes`] without taking a spawn slot: the caller already has one.
fn running_homes_now() -> Vec<PathBuf> {
    std::process::Command::new("ps")
        .args(["-axo", "command="])
        .output()
        .map(|o| homes_in_commands(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

fn homes_in_commands(ps: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for line in ps.lines() {
        // `command=` starts with the executable, whose path may hold spaces: take everything up
        // to the home. A match inside a later argument leaves a prefix that is no directory.
        let line = line.trim_start();
        let Some(at) = line.find("/.codex/packages/") else {
            continue;
        };
        let home = PathBuf::from(&line[..at + "/.codex".len()]);
        if !home.is_absolute() {
            continue;
        }
        if home.join("sessions").is_dir() && !out.contains(&home) {
            out.push(home);
        }
    }
    out
}

/// The nearest `<ancestor>/.codex` holding sessions, from `cwd` up: a tab can sit in a
/// subdirectory of a worktree that has its own home.
pub fn home_above(cwd: &str) -> Option<PathBuf> {
    Path::new(cwd)
        .ancestors()
        .map(|a| a.join(".codex"))
        .find(|h| h.join("sessions").is_dir())
}

/// User threads across several homes, deduplicated by thread id (the latest update wins), newest
/// first.
pub fn user_threads_in(homes: &[PathBuf], since: DateTime<Utc>) -> Vec<CodexThread> {
    let mut by_id: HashMap<String, CodexThread> = HashMap::new();
    for h in homes {
        for t in user_threads(h, since) {
            match by_id.get(&t.id) {
                Some(have) if have.updated >= t.updated => {}
                _ => {
                    by_id.insert(t.id.clone(), t);
                }
            }
        }
    }
    let mut out: Vec<CodexThread> = by_id.into_values().collect();
    out.sort_by(|a, b| b.updated.cmp(&a.updated));
    out
}

/// The newest `state_<n>.sqlite` in the Codex home.
pub fn state_db(home: &Path) -> Option<PathBuf> {
    let mut best: Option<(u32, PathBuf)> = None;
    for e in std::fs::read_dir(home).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(n) = name
            .strip_prefix("state_")
            .and_then(|r| r.strip_suffix(".sqlite"))
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        if best.as_ref().map(|(b, _)| n > *b).unwrap_or(true) {
            best = Some((n, e.path()));
        }
    }
    best.map(|(_, p)| p)
}

fn ms(v: i64) -> DateTime<Utc> {
    // Columns hold seconds or milliseconds depending on the version.
    let v = if v > 100_000_000_000 { v } else { v * 1000 };
    Utc.timestamp_millis_opt(v)
        .single()
        .unwrap_or_else(Utc::now)
}

/// User threads (not sub-agents, reviews or archived) updated since `since`, newest first.
pub fn user_threads(home: &Path, since: DateTime<Utc>) -> Vec<CodexThread> {
    threads_in_home(home, state_db(home).as_deref(), since).0
}

/// [`user_threads`] with the state db already found. The flag is false when the db could not be
/// read and the rollouts were scanned instead.
fn threads_in_home(
    home: &Path,
    db: Option<&Path>,
    since: DateTime<Utc>,
) -> (Vec<CodexThread>, bool) {
    match db {
        Some(db) => match threads_from_db(db, since) {
            Ok(ts) => (ts, true),
            Err(e) => {
                tracing::debug!("codex state db {}: {e:#}", db.display());
                (threads_from_rollouts(home, since), false)
            }
        },
        None => (threads_from_rollouts(home, since), true),
    }
}

/// `<db>-wal`, `<db>-shm`.
fn sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut s = db.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// `file:` URI for a path (SQLite wants `%`, `?` and `#` escaped).
fn sqlite_uri(db: &Path) -> String {
    let mut out = String::from("file:");
    for c in db.to_string_lossy().chars() {
        match c {
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3f"),
            '#' => out.push_str("%23"),
            c => out.push(c),
        }
    }
    out
}

/// Read a Codex state db without writing to it (#32).
///
/// Codex keeps its state db in WAL mode. An ordinary read-only connection writes to the `-shm`:
/// when it is the only connection (no Codex running in that home) it truncates the `-shm` and
/// rebuilds the 32 KiB wal-index (`unixLockSharedMemory`; the writes `fs_usage` showed on every
/// refresh), and otherwise it stores a read mark there. With `readonly_shm=1` SQLite maps the
/// `-shm` read-only and writes nothing, and still reads the latest commit:
/// - no other process has the db open: it reads the WAL itself into private memory
///   (`walBeginShmUnreliable`);
/// - Codex has it open: it locks an existing read mark at or below the WAL's last frame, which
///   only holds back the checkpointer, and reads up to that last frame (`walTryBeginRead`).
///
/// It fails instead (`SQLITE_READONLY_CANTINIT`, or no `-shm` at all because Codex closed the db
/// and SQLite removed it), and then an ordinary read-only open runs: one read mark, or an empty
/// `-wal` and the `-shm` created once. `immutable=1` is never used: it skips locking and the WAL
/// and reads stale or torn pages while Codex writes.
fn threads_from_db(db: &Path, since: DateTime<Utc>) -> anyhow::Result<Vec<CodexThread>> {
    match quiet_threads(db, since) {
        Ok(ts) => return Ok(ts),
        Err(e) => tracing::debug!("codex state db {} (readonly shm): {e:#}", db.display()),
    }
    let conn = rusqlite::Connection::open_with_flags(
        db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    query_threads(&conn, since)
}

/// The `readonly_shm=1` read of [`threads_from_db`].
fn quiet_threads(db: &Path, since: DateTime<Utc>) -> anyhow::Result<Vec<CodexThread>> {
    use rusqlite::OpenFlags as F;
    let conn = rusqlite::Connection::open_with_flags(
        format!("{}?mode=ro&readonly_shm=1", sqlite_uri(db)),
        F::SQLITE_OPEN_READ_ONLY | F::SQLITE_OPEN_URI | F::SQLITE_OPEN_NO_MUTEX,
    )?;
    query_threads(&conn, since)
}

fn query_threads(
    conn: &rusqlite::Connection,
    since: DateTime<Utc>,
) -> anyhow::Result<Vec<CodexThread>> {
    conn.busy_timeout(std::time::Duration::from_millis(500))?;
    let cols: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('threads')")?
        .query_map([], |r| r.get::<_, String>(0))?
        .filter_map(Result::ok)
        .collect();
    let has = |c: &str| cols.iter().any(|x| x == c);
    let pick = |c: &str, fallback: &str| {
        if has(c) {
            c.to_string()
        } else {
            fallback.to_string()
        }
    };
    let mut filters = vec!["1=1".to_string()];
    if has("archived") {
        filters.push("archived = 0".into());
    }
    if has("agent_path") {
        filters.push("agent_path IS NULL".into());
    }
    if has("thread_source") {
        filters.push("(thread_source IS NULL OR thread_source = 'user')".into());
    }
    let sql = format!(
        "SELECT id, rollout_path, cwd, {title}, {first}, {branch}, {source}, {created}, {updated} FROM threads WHERE {f} ORDER BY {updated} DESC LIMIT 500",
        title = pick("title", "''"),
        first = pick("first_user_message", "''"),
        branch = pick("git_branch", "NULL"),
        source = pick("source", "''"),
        created = pick("created_at_ms", "created_at"),
        updated = updated_col(&has),
        f = filters.join(" AND "),
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| {
        Ok(CodexThread {
            id: r.get(0)?,
            rollout_path: r.get(1)?,
            cwd: r.get(2)?,
            title: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            first_user_message: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            git_branch: r.get(5)?,
            source: r.get::<_, Option<String>>(6)?.unwrap_or_default(),
            created: ms(r.get::<_, Option<i64>>(7)?.unwrap_or(0)),
            updated: ms(r.get::<_, Option<i64>>(8)?.unwrap_or(0)),
        })
    })?;
    Ok(rows
        .filter_map(Result::ok)
        .filter(|t| t.updated >= since)
        .collect())
}

/// The thread's last update in ms. Rows written before a Codex upgrade can carry a NULL or stale
/// `updated_at_ms` beside a current `updated_at` (seconds): take the later of the two, or a busy
/// thread drops out of the index and its tab binds to an idle sibling.
fn updated_col(has: &dyn Fn(&str) -> bool) -> String {
    match (has("updated_at_ms"), has("updated_at")) {
        (true, true) => "MAX(COALESCE(updated_at_ms, 0), CASE WHEN COALESCE(updated_at, 0) > 100000000000 THEN updated_at ELSE COALESCE(updated_at, 0) * 1000 END)".into(),
        (true, false) => "updated_at_ms".into(),
        _ => "updated_at".into(),
    }
}

fn threads_from_rollouts(home: &Path, since: DateTime<Utc>) -> Vec<CodexThread> {
    let mut out = Vec::new();
    let mut stack = vec![(home.join("sessions"), 0)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 4 {
                stack.push((p, depth + 1));
                continue;
            }
            if p.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(meta) = std::fs::metadata(&p) else {
                continue;
            };
            let updated: DateTime<Utc> = meta
                .modified()
                .map(Into::into)
                .unwrap_or_else(|_| Utc::now());
            if updated < since {
                continue;
            }
            if let Some(t) = thread_from_meta(&p, updated) {
                out.push(t);
            }
        }
    }
    out.sort_by(|a, b| b.updated.cmp(&a.updated));
    out
}

fn thread_from_meta(path: &Path, updated: DateTime<Utc>) -> Option<CodexThread> {
    use std::io::BufRead;
    let f = std::fs::File::open(path).ok()?;
    let line = std::io::BufReader::new(f).lines().next()?.ok()?;
    let v: serde_json::Value = serde_json::from_str(&line).ok()?;
    let p = v.get("payload")?;
    let id = p.get("id")?.as_str()?.to_string();
    if let Some(sid) = p.get("session_id").and_then(|x| x.as_str()) {
        if sid != id {
            return None; // a sub-thread (review, spawned agent)
        }
    }
    if p.get("thread_source")
        .and_then(|x| x.as_str())
        .map(|s| s != "user")
        .unwrap_or(false)
    {
        return None;
    }
    // A spawned sub-agent names its parent (#19): it is never the tab's thread.
    if p.get("parent_thread_id")
        .map(|x| !x.is_null())
        .unwrap_or(false)
        || p.pointer("/source/subagent").is_some()
    {
        return None;
    }
    let created = p
        .get("timestamp")
        .and_then(|x| x.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or(updated);
    Some(CodexThread {
        id,
        rollout_path: path.to_string_lossy().into_owned(),
        cwd: p.get("cwd")?.as_str()?.to_string(),
        title: String::new(),
        first_user_message: String::new(),
        git_branch: None,
        source: p
            .get("source")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        created,
        updated,
    })
}

// ---- matching tabs to threads -------------------------------------------------------------

/// Pick the thread a Codex tab is showing. `taken`: threads bound to other tabs.
pub fn choose_thread<'a>(
    cwd: &str,
    proc_started: Option<DateTime<Utc>>,
    threads: &'a [CodexThread],
    taken: &[String],
) -> Option<(&'a CodexThread, &'static str)> {
    let cands: Vec<&CodexThread> = threads
        .iter()
        .filter(|t| t.cwd.trim_end_matches('/') == cwd.trim_end_matches('/'))
        .filter(|t| !taken.contains(&t.id))
        .collect();
    let newest = cands.iter().map(|t| t.updated).max()?;
    if let Some(start) = proc_started {
        // The thread the tab created, unless the user has since /resume'd another one there: a
        // start match counts only while it is about as recent as the newest candidate.
        let tol = chrono::Duration::minutes(10);
        if let Some(t) = cands
            .iter()
            .filter(|t| (t.created - start).abs() <= tol)
            .filter(|t| newest - t.updated <= tol)
            .min_by_key(|t| (t.created - start).abs())
        {
            return Some((t, "started"));
        }
    }
    cands
        .into_iter()
        .max_by_key(|t| t.updated)
        .map(|t| (t, "recent"))
}

// ---- reading rollouts ---------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum RolloutEvent {
    /// A user turn started (with the user's text when the rollout carries it).
    Prompt(Option<String>),
    /// A turn finished (`task_complete`) or was interrupted (`turn_aborted`), with the last
    /// agent message when present.
    TurnEnd(Option<String>),
}

/// Events in one rollout line.
pub fn parse_line(line: &str) -> Option<RolloutEvent> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let p = v.get("payload")?;
    match (
        v.get("type")?.as_str()?,
        p.get("type").and_then(|x| x.as_str()),
    ) {
        ("event_msg", Some("task_started")) => {
            let trigger = p
                .pointer("/turn_attribution/turn_trigger")
                .and_then(|x| x.as_str());
            matches!(trigger, Some("user") | None).then_some(RolloutEvent::Prompt(None))
        }
        ("event_msg", Some("user_message")) => Some(RolloutEvent::Prompt(
            p.get("message").and_then(|x| x.as_str()).map(String::from),
        )),
        ("event_msg", Some("task_complete")) => Some(RolloutEvent::TurnEnd(
            p.get("last_agent_message")
                .and_then(|x| x.as_str())
                .map(String::from),
        )),
        ("event_msg", Some("turn_aborted")) => Some(RolloutEvent::TurnEnd(None)),
        _ => None,
    }
}

/// Read complete lines appended since `offset`. Returns the lines and the new offset (just past
/// the last newline). A first read (`offset == None`) starts near the end and skips history.
pub fn read_new(path: &str, offset: Option<u64>) -> (Vec<String>, u64) {
    let Ok(mut f) = std::fs::File::open(path) else {
        return (vec![], offset.unwrap_or(0));
    };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let start = match offset {
        Some(o) if o <= len => o,
        _ => return (vec![], len), // first attach, or the file was replaced: start at the end
    };
    let cap = 8 << 20; // never read more than 8 MiB per poll
    let from = start.max(len.saturating_sub(cap));
    if f.seek(SeekFrom::Start(from)).is_err() {
        return (vec![], start);
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return (vec![], start);
    }
    let Some(last_nl) = buf.iter().rposition(|b| *b == b'\n') else {
        return (vec![], start);
    };
    let text = String::from_utf8_lossy(&buf[..=last_nl]);
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    if from > start {
        lines.remove(0); // partial line after a capped seek
    }
    (lines, from + last_nl as u64 + 1)
}

/// Whether the rollout's last turn is still open (started, not finished or aborted). Reads the
/// tail only.
pub fn turn_open(path: &str) -> bool {
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let (lines, _) = read_new(path, Some(len.saturating_sub(1 << 20)));
    lines
        .iter()
        .rev()
        .find_map(|l| parse_line(l))
        .map(|e| matches!(e, RolloutEvent::Prompt(_)))
        .unwrap_or(false)
}

/// Two observations of a tab's process start time name the same process. Unknown on either side
/// is not evidence of a new one.
fn same_process(a: Option<DateTime<Utc>>, b: Option<DateTime<Utc>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => (a - b).abs() <= chrono::Duration::seconds(5),
        _ => true,
    }
}

/// Where a tab's binding stands.
#[derive(Debug, Clone)]
pub struct Binding {
    pub thread: CodexThread,
    pub how: &'static str,
    pub offset: u64,
    /// Start time of the Codex process the tab was running when bound.
    pub proc_started: Option<DateTime<Utc>>,
    /// The bound thread has a turn in progress; Codex refuses `/resume` until it ends.
    pub in_turn: bool,
}

/// The `.codex` home a rollout lives in (`<home>/sessions/...`).
fn home_of_rollout(path: &str) -> Option<PathBuf> {
    Path::new(path)
        .ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "sessions"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

fn stat(p: &Path) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// What a state db looked like when it was read: its path, and mtime + size of it and its WAL.
/// Every Codex commit moves the WAL (appended frames, or a rewind with a new mtime) and every
/// checkpoint moves the db, so an equal stamp means the threads read last are still current.
#[derive(Debug, Clone, PartialEq)]
struct Stamp {
    db: PathBuf,
    db_at: (std::time::SystemTime, u64),
    wal_at: Option<(std::time::SystemTime, u64)>,
}

impl Stamp {
    fn of(db: &Path) -> Option<Stamp> {
        Some(Stamp {
            db: db.to_path_buf(),
            db_at: stat(db)?,
            // An empty WAL holds nothing: the same as none (a first ordinary open creates it).
            wal_at: stat(&sidecar(db, "-wal")).filter(|(_, len)| *len > 0),
        })
    }
}

/// One home's threads as last read.
#[derive(Debug, Default)]
struct HomeIndex {
    /// The home directory's mtime when `db` was looked up: a new `state_<n>.sqlite` changes it.
    dir_at: Option<std::time::SystemTime>,
    db: Option<PathBuf>,
    /// `None`: read again next refresh (no state db, a failed read, or a write during the read).
    stamp: Option<Stamp>,
    threads: Vec<CodexThread>,
}

/// One open Codex tab: its cwd and the home found above it when it appeared or moved.
#[derive(Debug)]
struct Tab {
    cwd: String,
    home: Option<PathBuf>,
}

/// Per-tab Codex state kept by the watcher.
///
/// Reads only what an open Codex tab needs (#32): nothing while no Codex tab is open; otherwise
/// the default home, the home above each tab's cwd, the home of each tab's bound thread, and the
/// homes of Codex processes running when a tab last appeared or changed cwd (`ps`, only then).
/// Tracked projects' `.codex` homes are left to the on-demand readers (`project_transcripts`,
/// `agent::read_dirs`, `doctor`). Each refresh stats a home's state db and WAL and reopens the db
/// only when they changed; homes without a state db (older Codex) are rescanned.
#[derive(Debug, Default)]
pub struct Tracker {
    pub bindings: HashMap<String, Binding>,
    threads: Vec<CodexThread>,
    refreshed: Option<std::time::Instant>,
    /// Open Codex tabs by pane.
    tabs: HashMap<String, Tab>,
    /// Homes of running Codex processes, found when a tab last appeared or changed cwd.
    running: Vec<PathBuf>,
    /// A tab appeared or changed cwd: refresh `running` at the next `threads` that gets a free
    /// spawn slot. `sync` runs under the registry write lock, so it never waits for one (#40).
    running_stale: bool,
    index: HashMap<PathBuf, HomeIndex>,
    /// State db opens and rollout scans, for tests and debugging.
    reads: usize,
    /// Tests: the default home instead of `codex_home()`, and no `ps`.
    default_home: Option<PathBuf>,
    no_ps: bool,
    /// Threads were set by a test: never re-read the disk.
    pinned: bool,
}

impl Tracker {
    #[cfg(test)]
    pub fn isolated(default_home: PathBuf) -> Tracker {
        Tracker {
            default_home: Some(default_home),
            no_ps: true,
            ..Tracker::default()
        }
    }

    /// State db opens and rollout scans so far.
    #[cfg(test)]
    pub fn reads(&self) -> usize {
        self.reads
    }

    /// Make the next `sync` refresh (tests; the refresh is otherwise at most every 10 s).
    #[cfg(test)]
    pub fn expire(&mut self) {
        self.refreshed = None;
    }

    /// The homes an open Codex tab needs, default first.
    fn live_homes(&self) -> Vec<PathBuf> {
        let mut out = vec![self.default_home.clone().unwrap_or_else(codex_home)];
        let bound = self
            .bindings
            .iter()
            .filter(|(p, _)| self.tabs.contains_key(*p))
            .filter_map(|(_, b)| home_of_rollout(&b.thread.rollout_path));
        let above = self.tabs.values().filter_map(|t| t.home.clone());
        for h in above.chain(bound).chain(self.running.iter().cloned()) {
            if !out.contains(&h) {
                out.push(h);
            }
        }
        out
    }

    /// The thread index of the live homes, refreshed at most every 10 s, and then only from the
    /// homes whose state db changed. No open Codex tab: nothing is read.
    pub fn threads(&mut self) -> &[CodexThread] {
        let due = self
            .refreshed
            .map(|t| t.elapsed().as_secs() >= 10)
            .unwrap_or(true);
        if self.pinned || !due || self.tabs.is_empty() {
            return &self.threads;
        }
        // A tab not bound yet may be waiting for its home to appear (Codex creates `sessions/`
        // with the first thread): look above its cwd again. Stats only, no `ps`.
        for (pane, tab) in self.tabs.iter_mut() {
            if tab.home.is_none() && !self.bindings.contains_key(pane) {
                tab.home = home_above(&tab.cwd);
            }
        }
        if self.running_stale && crate::throttle::try_spawn_slot() {
            self.running = running_homes_now();
            self.running_stale = false;
        }
        let homes = self.live_homes();
        self.index.retain(|h, _| homes.contains(h));
        let since = Utc::now() - chrono::Duration::days(30);
        for h in &homes {
            self.refresh_home(h, since);
        }
        let mut by_id: HashMap<&str, &CodexThread> = HashMap::new();
        for h in &homes {
            for t in self.index.get(h).map(|i| &i.threads[..]).unwrap_or(&[]) {
                match by_id.get(t.id.as_str()) {
                    Some(have) if have.updated >= t.updated => {}
                    _ => {
                        by_id.insert(&t.id, t);
                    }
                }
            }
        }
        let mut merged: Vec<CodexThread> = by_id.into_values().cloned().collect();
        merged.sort_by(|a, b| b.updated.cmp(&a.updated));
        self.threads = merged;
        self.refreshed = Some(std::time::Instant::now());
        &self.threads
    }

    /// Re-read one home unless its state db is as it was at the last read.
    fn refresh_home(&mut self, home: &Path, since: DateTime<Utc>) {
        let dir_at = std::fs::metadata(home).and_then(|m| m.modified()).ok();
        let have = self.index.get(home);
        let db = match have {
            Some(i) if dir_at.is_some() && i.dir_at == dir_at => i.db.clone(),
            _ => state_db(home),
        };
        // Stamped before the read: a commit during it leaves the stamp stale and forces a re-read.
        let before = db.as_deref().and_then(Stamp::of);
        if before.is_some() && have.and_then(|i| i.stamp.as_ref()) == before.as_ref() {
            return;
        }
        if have.is_none() && db.is_none() && !home.join("sessions").is_dir() {
            // No Codex here (a default home that was never used): nothing to read or remember.
            return;
        }
        self.reads += 1;
        let (threads, ok) = threads_in_home(home, db.as_deref(), since);
        let after = db.as_deref().and_then(Stamp::of);
        let stamp = before.filter(|b| ok && after.as_ref() == Some(b));
        self.index.insert(
            home.to_path_buf(),
            HomeIndex {
                dir_at,
                db,
                stamp,
                threads,
            },
        );
    }

    /// Note an open Codex tab. A new tab, or one whose cwd changed, rediscovers homes: the one
    /// above its cwd, and those of running Codex processes (`ps`).
    fn see_tab(&mut self, pane: &str, cwd: &str) {
        if self.tabs.get(pane).is_some_and(|t| t.cwd == cwd) {
            return;
        }
        self.tabs.insert(
            pane.to_string(),
            Tab {
                cwd: cwd.to_string(),
                home: home_above(cwd),
            },
        );
        if !self.no_ps && !self.pinned {
            self.running_stale = true;
        }
        self.refreshed = None;
    }

    /// The pane is no longer a Codex tab (Codex exited). Its binding stays, so the same thread
    /// in a restarted Codex is not announced as new; its homes stop being read.
    pub fn leave(&mut self, pane: &str) {
        // The index stays: reads stop with the last tab, and a Codex child that briefly holds
        // the foreground must not cost a full re-read when Codex is back.
        self.tabs.remove(pane);
    }

    #[cfg(test)]
    pub fn set_threads(&mut self, threads: Vec<CodexThread>) {
        self.threads = threads;
        self.refreshed = Some(std::time::Instant::now());
        self.pinned = true;
    }

    /// Bind (or re-bind) a Codex tab and return the events since the last call. A new binding
    /// returns `None` for the events and the caller announces it as a SessionStart.
    pub fn sync(
        &mut self,
        pane: &str,
        cwd: &str,
        proc_started: Option<DateTime<Utc>>,
        working: bool,
    ) -> Option<(CodexThread, Option<Vec<RolloutEvent>>)> {
        self.see_tab(pane, cwd);
        let taken: Vec<String> = self
            .bindings
            .iter()
            .filter(|(p, _)| p.as_str() != pane)
            .map(|(_, b)| b.thread.id.clone())
            .collect();
        let threads = self.threads().to_vec();
        let current = self.bindings.get(pane).cloned();
        // `/resume`: the tab left its thread for another one, which the start time cannot name.
        let mut resumed = false;
        let now = Utc::now();
        let fresh = |b: &Binding| {
            threads
                .iter()
                .find(|t| t.id == b.thread.id)
                .map(|t| t.updated)
                .unwrap_or(b.thread.updated)
        };
        let rebind = match &current {
            None => true,
            Some(b) if b.thread.cwd != cwd => true,
            // A new Codex process in the tab: decide again. The start time is derived from
            // `ps etime` each poll, so it jitters by a second or so for the same process.
            Some(b) if !same_process(b.proc_started, proc_started) => true,
            // Mid-turn the thread is still this tab's, however long a tool call keeps it quiet
            // (bounded: a turn that died without an end line must not pin the tab forever).
            Some(b) if b.in_turn && now - fresh(b) < chrono::Duration::minutes(30) => false,
            // Working, its thread still for a minute, another same-cwd thread moving: /resume.
            Some(b) => {
                let fresh = fresh(b);
                resumed = working
                    && now - fresh > chrono::Duration::seconds(60)
                    && threads.iter().any(|t| {
                        t.id != b.thread.id
                            && t.cwd == cwd
                            && !taken.contains(&t.id)
                            && now - t.updated < chrono::Duration::seconds(30)
                    });
                resumed
            }
        };
        if rebind {
            let (t, how) = if resumed {
                let mut away = taken.clone();
                away.extend(current.as_ref().map(|b| b.thread.id.clone()));
                choose_thread(cwd, None, &threads, &away).map(|(t, _)| (t, "resumed"))?
            } else {
                choose_thread(cwd, proc_started, &threads, &taken)?
            };
            if let Some(b) = self.bindings.get_mut(pane).filter(|b| b.thread.id == t.id) {
                b.proc_started = proc_started;
                return self.events(pane);
            }
            let (_, offset) = read_new(&t.rollout_path, None);
            self.bindings.insert(
                pane.to_string(),
                Binding {
                    thread: t.clone(),
                    how,
                    offset,
                    proc_started,
                    in_turn: turn_open(&t.rollout_path),
                },
            );
            return Some((t.clone(), None));
        }
        self.events(pane)
    }

    /// The tab a thread is bound to.
    pub fn pane_of(&self, thread_id: &str) -> Option<String> {
        self.bindings
            .iter()
            .find(|(_, b)| b.thread.id == thread_id)
            .map(|(p, _)| p.clone())
    }

    fn events(&mut self, pane: &str) -> Option<(CodexThread, Option<Vec<RolloutEvent>>)> {
        let b = self.bindings.get_mut(pane)?;
        let (lines, offset) = read_new(&b.thread.rollout_path, Some(b.offset));
        b.offset = offset;
        let evs: Vec<RolloutEvent> = lines.iter().filter_map(|l| parse_line(l)).collect();
        if let Some(e) = evs.last() {
            b.in_turn = matches!(e, RolloutEvent::Prompt(_));
        }
        Some((b.thread.clone(), Some(evs)))
    }

    pub fn forget(&mut self, pane: &str) {
        self.leave(pane);
        self.bindings.remove(pane);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rollout under `<home>/sessions/2026/11/01/` whose first line is `meta`.
    pub(crate) fn write_rollout(home: &Path, id: &str, meta: serde_json::Value) -> PathBuf {
        let d = home.join("sessions/2026/11/01");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(format!("rollout-2026-11-01T15-57-41-{id}.jsonl"));
        let line = serde_json::json!({"type": "session_meta", "payload": meta});
        std::fs::write(&p, format!("{line}\n{STARTED}\n")).unwrap();
        p
    }

    #[test]
    fn worktree_codex_homes_are_discovered_beside_the_default() {
        let d = tempfile::tempdir().unwrap();
        let default = d.path().join("home/.codex");
        let wt = d.path().join("epic-10");
        let bare = d.path().join("no-codex");
        let running = d.path().join("other");
        for p in [&default, &bare] {
            std::fs::create_dir_all(p).unwrap();
        }
        std::fs::create_dir_all(wt.join(".codex/sessions")).unwrap();
        std::fs::create_dir_all(running.join(".codex/sessions")).unwrap();
        let dirs = vec![
            wt.to_string_lossy().into_owned(),
            bare.to_string_lossy().into_owned(),
        ];
        let spaced = d.path().join("My Drive/wt");
        std::fs::create_dir_all(spaced.join(".codex/sessions")).unwrap();
        let ps = format!(
            "  {s}/.codex/packages/app-server-daemon/releases/0.166.0/bin/codex app-server\nclaude --add-dir {r}/.codex/packages/x\n{r}/.codex/packages/app-server-daemon/releases/0.166.0/bin/codex app-server --listen unix://\n{r}/.codex/packages/app-server-daemon/releases/0.166.0/bin/codex app-server daemon pid-update-loop\n/usr/bin/zsh -l\n/gone/.codex/packages/x/bin/codex app-server\n",
            r = running.display(),
            s = spaced.display()
        );
        let homes = homes_from(default.clone(), &dirs, homes_in_commands(&ps));
        assert_eq!(
            homes,
            vec![
                default,
                wt.join(".codex"),
                spaced.join(".codex"),
                running.join(".codex")
            ]
        );
        // A tab in a subdirectory of an untracked worktree finds the worktree's home.
        let sub = wt.join("crates/x");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(home_above(&sub.to_string_lossy()), Some(wt.join(".codex")));
        assert_eq!(home_above(&bare.to_string_lossy()), None);
    }

    #[test]
    fn threads_in_a_worktree_home_skip_sub_agents_and_guardians() {
        let d = tempfile::tempdir().unwrap();
        let default = d.path().join("home/.codex");
        std::fs::create_dir_all(&default).unwrap();
        let wt = d.path().join("epic-10");
        let cwd = wt.to_string_lossy().into_owned();
        let home = wt.join(".codex");
        let parent = "01a198e7-5a62-7c93-a8fd-aa3dc987af7c";
        let user = serde_json::json!({"id": parent, "session_id": parent, "cwd": cwd,
            "timestamp": "2026-11-01T20:57:41.269Z", "source": "cli", "thread_source": "user"});
        let rollout = write_rollout(&home, parent, user);
        // A spawned agent shares the parent's session_id in some versions; a guardian review.
        write_rollout(
            &home,
            "01a19f2c-sub",
            serde_json::json!({"id": "01a19f2c-sub",
            "session_id": "01a19f2c-sub", "parent_thread_id": parent, "cwd": cwd,
            "source": {"subagent": {"thread_spawn": {}}}}),
        );
        write_rollout(
            &home,
            "01a19f2c-sub2",
            serde_json::json!({"id": "01a19f2c-sub2",
            "session_id": parent, "cwd": cwd}),
        );
        write_rollout(
            &home,
            "01a19f4d-guard",
            serde_json::json!({"id": "01a19f4d-guard",
            "session_id": "01a19f4d-guard", "cwd": cwd, "thread_source": "guardian_review"}),
        );
        let since = Utc::now() - chrono::Duration::days(1);
        assert!(user_threads_in(std::slice::from_ref(&default), since).is_empty());
        let ts = user_threads_in(
            &homes_from(default, std::slice::from_ref(&cwd), vec![]),
            since,
        );
        let ids: Vec<&str> = ts.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec![parent]);
        assert_eq!(ts[0].rollout_path, rollout.to_string_lossy());
        // ...and the tab in that worktree binds to it.
        let mut tr = Tracker::default();
        tr.set_threads(ts);
        let (t, evs) = tr.sync("19BB11B7", &cwd, None, true).unwrap();
        assert_eq!((t.id.as_str(), evs.is_none()), (parent, true));
        assert_eq!(tr.pane_of(parent).as_deref(), Some("19BB11B7"));
    }

    #[test]
    fn a_thread_seen_in_two_homes_is_listed_once() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a/.codex"), d.path().join("b/.codex"));
        let meta = serde_json::json!({"id": "t1", "cwd": "/w"});
        let older = write_rollout(&a, "t1", meta.clone());
        let newer = write_rollout(&b, "t1", meta);
        std::fs::File::options()
            .write(true)
            .open(&older)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
        let since = Utc::now() - chrono::Duration::days(1);
        for homes in [[a.clone(), b.clone()], [b, a]] {
            let ts = user_threads_in(&homes, since);
            assert_eq!(ts.len(), 1);
            assert_eq!(
                ts[0].rollout_path,
                newer.to_string_lossy(),
                "the latest update wins"
            );
        }
    }

    fn thread(id: &str, cwd: &str, created_min_ago: i64, updated_min_ago: i64) -> CodexThread {
        let now = Utc::now();
        CodexThread {
            id: id.into(),
            rollout_path: format!("/r/{id}.jsonl"),
            cwd: cwd.into(),
            title: String::new(),
            first_user_message: String::new(),
            git_branch: None,
            source: "cli".into(),
            created: now - chrono::Duration::minutes(created_min_ago),
            updated: now - chrono::Duration::minutes(updated_min_ago),
        }
    }

    #[test]
    fn matches_by_start_time_then_recency_and_respects_taken() {
        let ts = vec![
            thread("old", "/w/app", 6000, 1),
            thread("mine", "/w/app", 300, 30),
            thread("other", "/w/lib", 300, 0),
        ];
        let started = Some(Utc::now() - chrono::Duration::minutes(302));
        // "mine" was created by the tab but "old" is the one moving now (the user resumed it)
        assert_eq!(
            choose_thread("/w/app", started, &ts, &[]).map(|(t, h)| (t.id.as_str(), h)),
            Some(("old", "recent"))
        );
        let fresh = vec![
            thread("old", "/w/app", 6000, 9),
            thread("mine", "/w/app", 300, 1),
        ];
        assert_eq!(
            choose_thread("/w/app", started, &fresh, &[]).map(|(t, h)| (t.id.as_str(), h)),
            Some(("mine", "started"))
        );
        assert_eq!(
            choose_thread("/w/app", None, &ts, &[]).map(|(t, h)| (t.id.as_str(), h)),
            Some(("old", "recent"))
        );
        assert_eq!(
            choose_thread("/w/app", None, &ts, &["old".into()])
                .unwrap()
                .0
                .id,
            "mine"
        );
        assert!(choose_thread("/w/none", None, &ts, &[]).is_none());
    }

    /// Two threads in one cwd, each with a real rollout. `resumed` was /resume'd elsewhere
    /// and keeps moving; `mine` is the tab's.
    fn same_cwd_pair(d: &Path, mine_lines: &[&str]) -> Vec<CodexThread> {
        let now = Utc::now();
        let mut ts = vec![];
        for (id, lines, updated_secs_ago) in [("mine", mine_lines, 600), ("other", &[][..], 5)] {
            let p = d.join(format!("rollout-{id}.jsonl"));
            std::fs::write(
                &p,
                lines.iter().map(|l| format!("{l}\n")).collect::<String>(),
            )
            .unwrap();
            let mut t = thread(id, "/w/app", 300, 0);
            t.rollout_path = p.to_string_lossy().into_owned();
            t.updated = now - chrono::Duration::seconds(updated_secs_ago);
            ts.push(t);
        }
        ts
    }

    const STARTED: &str = r#"{"type":"event_msg","payload":{"type":"task_started","turn_attribution":{"turn_trigger":"user"}}}"#;
    const DONE: &str =
        r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"ok"}}"#;

    #[test]
    fn a_thread_mid_turn_keeps_its_tab_however_quiet() {
        let d = tempfile::tempdir().unwrap();
        let ts = same_cwd_pair(d.path(), &[STARTED]);
        let started = Some(Utc::now() - chrono::Duration::minutes(301));
        let mut tr = Tracker::default();
        tr.set_threads(ts.clone());
        let (t, evs) = tr.sync("P", "/w/app", started, false).unwrap();
        assert_eq!((t.id.as_str(), evs.is_none()), ("mine", true));
        assert!(
            tr.bindings["P"].in_turn,
            "the open turn is read from the rollout tail"
        );
        // A ten-minute cargo build: the tab is working, `mine` is still, `other` moves.
        assert_eq!(tr.sync("P", "/w/app", started, true).unwrap().0.id, "mine");
        // The turn ends; the user /resumes `other` in this tab and it moves while `mine` is still.
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&ts[0].rollout_path)
            .unwrap();
        use std::io::Write;
        writeln!(f, "{DONE}").unwrap();
        let (_, evs) = tr.sync("P", "/w/app", started, false).unwrap();
        assert_eq!(evs.unwrap(), vec![RolloutEvent::TurnEnd(Some("ok".into()))]);
        assert!(!tr.bindings["P"].in_turn);
        assert_eq!(tr.sync("P", "/w/app", started, true).unwrap().0.id, "other");
    }

    #[test]
    fn the_same_process_seen_again_keeps_its_binding() {
        // `ps etime` has whole seconds; Utc::now() - etime moves a little every poll.
        let d = tempfile::tempdir().unwrap();
        let ts = same_cwd_pair(d.path(), &[DONE]);
        let started = Utc::now() - chrono::Duration::minutes(301);
        let mut tr = Tracker::default();
        tr.set_threads(ts);
        assert_eq!(
            tr.sync("P", "/w/app", Some(started), false).unwrap().0.id,
            "mine"
        );
        // The user /resumes `other`; the next polls see the same process a second or so off.
        assert_eq!(
            tr.sync("P", "/w/app", Some(started), true).unwrap().0.id,
            "other"
        );
        for jitter_ms in [400, -900, 1300] {
            let seen = Some(started + chrono::Duration::milliseconds(jitter_ms));
            let (t, evs) = tr.sync("P", "/w/app", seen, false).unwrap();
            assert_eq!(
                (t.id.as_str(), evs.is_some()),
                ("other", true),
                "jitter {jitter_ms}ms"
            );
        }
        // Start time unknown this poll (foreground was a Codex child): not a new process either.
        assert!(tr.sync("P", "/w/app", None, false).unwrap().1.is_some());
    }

    #[test]
    fn a_turn_that_never_ended_stops_pinning_the_tab() {
        let d = tempfile::tempdir().unwrap();
        let mut ts = same_cwd_pair(d.path(), &[STARTED]);
        let started = Some(Utc::now() - chrono::Duration::minutes(301));
        let mut tr = Tracker::default();
        tr.set_threads(ts.clone());
        assert_eq!(tr.sync("P", "/w/app", started, false).unwrap().0.id, "mine");
        assert!(tr.bindings["P"].in_turn);
        // The turn died without an end line and `mine` has been still for 45 minutes.
        ts[0].updated = Utc::now() - chrono::Duration::minutes(45);
        tr.set_threads(ts);
        assert_eq!(tr.sync("P", "/w/app", started, true).unwrap().0.id, "other");
    }

    #[test]
    fn a_new_codex_process_in_the_tab_decides_again() {
        let d = tempfile::tempdir().unwrap();
        let mut ts = same_cwd_pair(d.path(), &[STARTED]);
        let first = Some(Utc::now() - chrono::Duration::minutes(301));
        let mut tr = Tracker::default();
        tr.set_threads(ts.clone());
        assert_eq!(tr.sync("P", "/w/app", first, false).unwrap().0.id, "mine");
        // The user quit Codex mid-turn and started a new one, which created `other` just now.
        ts[1].created = Utc::now() - chrono::Duration::seconds(10);
        tr.set_threads(ts);
        let again = Some(Utc::now() - chrono::Duration::seconds(12));
        let (t, evs) = tr.sync("P", "/w/app", again, false).unwrap();
        assert_eq!((t.id.as_str(), evs.is_none()), ("other", true));
        assert_eq!(tr.pane_of("other").as_deref(), Some("P"));
        assert_eq!(tr.pane_of("mine"), None);
        // Same process, same thread: no new binding.
        assert!(tr.sync("P", "/w/app", again, false).unwrap().1.is_some());
    }

    #[test]
    fn a_stale_updated_at_ms_does_not_hide_a_busy_thread() {
        let d = tempfile::tempdir().unwrap();
        let c = rusqlite::Connection::open(d.path().join("state_5.sqlite")).unwrap();
        c.execute_batch(
            "CREATE TABLE threads (id TEXT, rollout_path TEXT, cwd TEXT, created_at INTEGER, updated_at INTEGER, created_at_ms INTEGER, updated_at_ms INTEGER);",
        )
        .unwrap();
        let now = Utc::now().timestamp();
        c.execute(
            "INSERT INTO threads VALUES ('busy', '/r/b.jsonl', '/w/app', ?1, ?2, NULL, NULL)",
            rusqlite::params![now - 86400 * 5, now - 30],
        )
        .unwrap();
        c.execute(
            "INSERT INTO threads VALUES ('idle', '/r/i.jsonl', '/w/app', ?1, ?2, ?3, ?4)",
            rusqlite::params![
                now - 86400 * 4,
                now - 86400,
                (now - 86400 * 4) * 1000,
                (now - 86400) * 1000
            ],
        )
        .unwrap();
        drop(c);
        let ts = user_threads(d.path(), Utc::now() - chrono::Duration::days(30));
        assert_eq!(
            ts.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["busy", "idle"]
        );
        assert!(Utc::now() - ts[0].updated < chrono::Duration::minutes(1));
    }

    #[test]
    fn parses_turns_and_skips_review_turns() {
        let started_user = r#"{"type":"event_msg","payload":{"type":"task_started","turn_attribution":{"turn_trigger":"user"}}}"#;
        let started_review = r#"{"type":"event_msg","payload":{"type":"task_started","turn_attribution":{"turn_trigger":"guardian_review"}}}"#;
        let done = r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"PR #20 merged. Closes #20"}}"#;
        let aborted =
            r#"{"type":"event_msg","payload":{"type":"turn_aborted","reason":"interrupted"}}"#;
        assert_eq!(parse_line(started_user), Some(RolloutEvent::Prompt(None)));
        assert_eq!(parse_line(started_review), None);
        assert_eq!(
            parse_line(done),
            Some(RolloutEvent::TurnEnd(Some(
                "PR #20 merged. Closes #20".into()
            )))
        );
        assert_eq!(parse_line(aborted), Some(RolloutEvent::TurnEnd(None)));
        assert_eq!(parse_line("not json"), None);
    }

    #[test]
    fn tails_only_new_complete_lines() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("r.jsonl");
        std::fs::write(&p, "old1\nold2\n").unwrap();
        let ps = p.to_string_lossy().to_string();
        let (first, off) = read_new(&ps, None);
        assert!(first.is_empty(), "history is not replayed");
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        write!(f, "new1\npart").unwrap();
        let (lines, off2) = read_new(&ps, Some(off));
        assert_eq!(lines, vec!["new1".to_string()]);
        writeln!(f, "ial").unwrap();
        let (lines, _) = read_new(&ps, Some(off2));
        assert_eq!(lines, vec!["partial".to_string()]);
    }

    #[test]
    fn reads_threads_from_a_state_db_and_falls_back_to_rollouts() {
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("state_5.sqlite");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE threads (id TEXT, rollout_path TEXT, cwd TEXT, title TEXT, first_user_message TEXT, git_branch TEXT, source TEXT,
               created_at INTEGER, updated_at INTEGER, created_at_ms INTEGER, updated_at_ms INTEGER, archived INTEGER, agent_path TEXT, thread_source TEXT);",
        )
        .unwrap();
        let now = Utc::now().timestamp_millis();
        for (id, agent, src) in [
            ("t-user", None::<&str>, "user"),
            ("t-sub", Some("/root/x"), "user"),
            ("t-review", None, "guardian"),
        ] {
            c.execute(
                "INSERT INTO threads VALUES (?1, '/r/x.jsonl', '/w/app', 'Fix login', 'fix the login test', 'main', 'cli', 0, 0, ?2, ?2, 0, ?3, ?4)",
                rusqlite::params![id, now, agent, src],
            )
            .unwrap();
        }
        drop(c);
        let ts = user_threads(d.path(), Utc::now() - chrono::Duration::days(1));
        assert_eq!(
            ts.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["t-user"]
        );
        assert_eq!(ts[0].title, "Fix login");

        let e = tempfile::tempdir().unwrap();
        let day = e.path().join("sessions/2026/10/24");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("rollout-a-main.jsonl"), r#"{"type":"session_meta","payload":{"id":"main","session_id":"main","cwd":"/w/app","thread_source":"user","timestamp":"2026-10-24T10:00:00Z"}}"#.to_string() + "\n").unwrap();
        std::fs::write(
            day.join("rollout-b-sub.jsonl"),
            r#"{"type":"session_meta","payload":{"id":"sub","session_id":"main","cwd":"/w/app"}}"#
                .to_string()
                + "\n",
        )
        .unwrap();
        let ts = user_threads(e.path(), Utc::now() - chrono::Duration::days(1));
        assert_eq!(
            ts.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["main"]
        );
    }

    const THREADS_DDL: &str = "PRAGMA journal_mode=WAL; CREATE TABLE threads (id TEXT, rollout_path TEXT, cwd TEXT, created_at INTEGER, updated_at INTEGER, created_at_ms INTEGER, updated_at_ms INTEGER, archived INTEGER, agent_path TEXT, thread_source TEXT);";

    fn insert_thread(c: &rusqlite::Connection, id: &str, rollout: &str, cwd: &str) {
        let now = Utc::now().timestamp_millis();
        c.execute(
            "INSERT INTO threads VALUES (?1, ?2, ?3, 0, 0, ?4, ?4, 0, NULL, 'user')",
            rusqlite::params![id, rollout, cwd, now],
        )
        .unwrap();
    }

    fn ids(ts: &[CodexThread]) -> Vec<&str> {
        let mut v: Vec<&str> = ts.iter().map(|t| t.id.as_str()).collect();
        v.sort();
        v
    }

    fn age(p: &Path) {
        std::fs::File::options()
            .write(true)
            .open(p)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
            .unwrap();
    }

    fn mtime(p: &Path) -> std::time::SystemTime {
        std::fs::metadata(p).unwrap().modified().unwrap()
    }

    /// A home whose Codex is gone, its last commits still in the WAL (#32): the read sees them and
    /// leaves the `-shm` alone, where an ordinary read-only open truncates and rebuilds it.
    #[test]
    fn an_idle_state_db_is_read_without_writing_its_shm() {
        let d = tempfile::tempdir().unwrap();
        let live = d.path().join("live/state_5.sqlite");
        std::fs::create_dir_all(live.parent().unwrap()).unwrap();
        let w = rusqlite::Connection::open(&live).unwrap();
        w.execute_batch(THREADS_DDL).unwrap();
        w.execute_batch("PRAGMA wal_autocheckpoint=0;").unwrap();
        insert_thread(&w, "in-wal", "/r/a.jsonl", "/w/app");
        // Snapshot the files while the writer is up, as a crashed or killed Codex leaves them.
        let copy = |name: &str| {
            let to = d.path().join(name);
            std::fs::create_dir_all(&to).unwrap();
            for f in ["state_5.sqlite", "state_5.sqlite-wal", "state_5.sqlite-shm"] {
                std::fs::copy(live.parent().unwrap().join(f), to.join(f)).unwrap();
            }
            to.join("state_5.sqlite")
        };
        let (quiet, plain) = (copy("quiet"), copy("plain"));
        drop(w);
        assert!(std::fs::metadata(sidecar(&quiet, "-wal")).unwrap().len() > 0);
        for db in [&quiet, &plain] {
            age(&sidecar(db, "-shm"));
        }
        let since = Utc::now() - chrono::Duration::days(1);
        let shm_before = std::fs::read(sidecar(&quiet, "-shm")).unwrap();
        let stamp = mtime(&sidecar(&quiet, "-shm"));
        assert_eq!(
            ids(&threads_from_db(&quiet, since).unwrap()),
            vec!["in-wal"]
        );
        assert_eq!(mtime(&sidecar(&quiet, "-shm")), stamp, "-shm not written");
        assert_eq!(std::fs::read(sidecar(&quiet, "-shm")).unwrap(), shm_before);
        // The control: the open this replaces writes the -shm.
        let stamp = mtime(&sidecar(&plain, "-shm"));
        let c = rusqlite::Connection::open_with_flags(
            &plain,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_eq!(ids(&query_threads(&c, since).unwrap()), vec!["in-wal"]);
        drop(c);
        assert_ne!(mtime(&sidecar(&plain, "-shm")), stamp);
    }

    /// Codex (another process) has the db open: the quiet read returns the latest commit and
    /// writes nothing, whether or not a read mark sits on the WAL's last frame.
    #[test]
    fn a_live_state_db_read_always_sees_the_last_commit() {
        use std::io::{BufRead, Write};
        let Ok(mut cli) = std::process::Command::new("sqlite3")
            .arg("-batch")
            .arg(":memory:")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
        else {
            eprintln!("no sqlite3 on PATH: skipped");
            return;
        };
        let d = tempfile::tempdir().unwrap();
        let db = d.path().join("state_5.sqlite");
        let mut stdin = cli.stdin.take().unwrap();
        let mut out = std::io::BufReader::new(cli.stdout.take().unwrap());
        let mut run = |sql: &str| {
            writeln!(stdin, "{sql}\nSELECT 'ok';").unwrap();
            stdin.flush().unwrap();
            loop {
                let mut l = String::new();
                out.read_line(&mut l).unwrap();
                if l.trim() == "ok" {
                    break;
                }
            }
        };
        run(&format!(".open '{}'", db.display()));
        run(THREADS_DDL);
        run("INSERT INTO threads VALUES ('t1', '/r/1.jsonl', '/w/app', 0, 0, 0, 0, 0, NULL, 'user');");
        let since = Utc::now() - chrono::Duration::days(30_000);
        // The quiet read itself, after each commit: the latest rows, and the -shm untouched.
        let quiet = |want: Vec<&str>| {
            age(&sidecar(&db, "-shm"));
            let stamp = mtime(&sidecar(&db, "-shm"));
            // A read mark goes through the mmap'd -shm, which need not move its mtime: compare bytes.
            let bytes = std::fs::read(sidecar(&db, "-shm")).unwrap();
            assert_eq!(ids(&quiet_threads(&db, since).unwrap()), want);
            assert_eq!(mtime(&sidecar(&db, "-shm")), stamp, "-shm not written");
            assert_eq!(
                std::fs::read(sidecar(&db, "-shm")).unwrap(),
                bytes,
                "-shm not written"
            );
        };
        // The insert left no read mark on the WAL's last frame; the read still sees it.
        quiet(vec!["t1"]);
        run("SELECT count(*) FROM threads;");
        quiet(vec!["t1"]);
        run("INSERT INTO threads VALUES ('t2', '/r/2.jsonl', '/w/app', 0, 0, 0, 0, 0, NULL, 'user');");
        quiet(vec!["t1", "t2"]);
        assert_eq!(ids(&threads_from_db(&db, since).unwrap()), vec!["t1", "t2"]);
        drop(stdin);
        let _ = cli.wait();
    }

    /// A tab's home is reopened only when its state db or WAL changed; tracked homes that no
    /// tab uses are never read (#32).
    #[test]
    fn an_unchanged_state_db_is_not_reopened() {
        let d = tempfile::tempdir().unwrap();
        let default = d.path().join("home/.codex"); // never used: no sessions, no db
        std::fs::create_dir_all(&default).unwrap();
        let (a, b) = (d.path().join("wt-a"), d.path().join("wt-b"));
        let mut rollouts = vec![];
        for wt in [&a, &b] {
            let home = wt.join(".codex");
            let cwd = wt.to_string_lossy().into_owned();
            let r = write_rollout(&home, "x", serde_json::json!({"id": "x", "cwd": cwd}));
            let c = rusqlite::Connection::open(home.join("state_5.sqlite")).unwrap();
            c.execute_batch(THREADS_DDL).unwrap();
            let id = format!("t-{}", wt.file_name().unwrap().to_string_lossy());
            insert_thread(&c, &id, &r.to_string_lossy(), &cwd);
            rollouts.push(r);
        }
        let cwd_a = a.to_string_lossy().into_owned();
        let mut tr = Tracker::isolated(default.clone());
        let (t, evs) = tr.sync("P", &cwd_a, None, false).unwrap();
        assert_eq!((t.id.as_str(), evs.is_none()), ("t-wt-a", true));
        assert_eq!(
            tr.reads(),
            1,
            "only the tab's home; wt-b and the unused default are not read"
        );
        for _ in 0..3 {
            tr.expire();
            tr.sync("P", &cwd_a, None, false).unwrap();
        }
        assert_eq!(tr.reads(), 1, "unchanged stat: no reopen");
        // Codex records a new thread in the tab's home: the next refresh reads it.
        let c = rusqlite::Connection::open(a.join(".codex/state_5.sqlite")).unwrap();
        insert_thread(&c, "t-new", &rollouts[0].to_string_lossy(), &cwd_a);
        drop(c);
        tr.expire();
        tr.sync("P", &cwd_a, None, false).unwrap();
        assert_eq!(tr.reads(), 2);
        assert_eq!(ids(tr.threads()), vec!["t-new", "t-wt-a"]);
        // Codex exits in the tab: nothing more is read, whatever changes.
        tr.leave("P");
        let c = rusqlite::Connection::open(a.join(".codex/state_5.sqlite")).unwrap();
        insert_thread(&c, "t-later", &rollouts[0].to_string_lossy(), &cwd_a);
        drop(c);
        tr.expire();
        tr.threads();
        assert_eq!(tr.reads(), 2, "no Codex tab: no reads");
    }

    #[test]
    fn a_rollout_names_its_home() {
        assert_eq!(
            home_of_rollout("/v/wt/.codex/sessions/2026/11/01/rollout-x.jsonl"),
            Some(PathBuf::from("/v/wt/.codex"))
        );
        assert_eq!(home_of_rollout("/r/x.jsonl"), None);
    }
}
