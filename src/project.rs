//! Projects: every session is linked to the project its cwd belongs to, deduped by GitHub
//! repository (numeric repo id when `gh` can resolve it, else the `github.com/owner/name` slug),
//! never by session or worktree. A worktree, or a second clone of the same repository, is
//! subsumed into that one project. Records live in `~/.iterm-orchestrator/projects/<key>.json`.
//!
//! A project is *tracked* as soon as a session runs in it, and *registered* when the user adds it
//! (`iterm-orchestrator project add`). Registered projects get the nightly per-project review.

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// What `git` says about a directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitInfo {
    /// `git rev-parse --show-toplevel`: the worktree the cwd is in.
    pub toplevel: String,
    /// The main worktree (parent of the common git dir). Equal to `toplevel` outside a linked worktree.
    pub main_root: String,
    pub branch: Option<String>,
    pub remote: Option<String>,
}

impl GitInfo {
    pub fn is_linked_worktree(&self) -> bool {
        self.toplevel != self.main_root
    }
}

async fn git(dir: &str, args: &[&str]) -> Option<String> {
    crate::throttle::spawn_slot().await;
    let fut = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let out = tokio::time::timeout(Duration::from_secs(5), fut)
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// Toplevel, common dir and branch in one `git rev-parse` (each spawn costs a throttle slot,
/// #39). An unborn branch makes `--abbrev-ref HEAD` fail the whole call: fall back to the two
/// path queries alone.
async fn rev_parse(cwd: &str) -> Option<(String, Option<String>, Option<String>)> {
    if let Some(out) = git(
        cwd,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
            "--abbrev-ref",
            "HEAD",
        ],
    )
    .await
    {
        if let Some(r) = parse_rev_parse(&out) {
            return Some(r);
        }
    }
    let out = git(
        cwd,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-common-dir",
        ],
    )
    .await?;
    let mut it = out.lines();
    let toplevel = it.next()?.to_string();
    Some((toplevel, it.next().map(str::to_string), None))
}

fn parse_rev_parse(out: &str) -> Option<(String, Option<String>, Option<String>)> {
    let lines: Vec<&str> = out.lines().collect();
    match lines.as_slice() {
        [top, common, branch] => Some((
            top.to_string(),
            Some(common.to_string()),
            Some(branch.to_string()),
        )),
        _ => None,
    }
}

pub async fn git_info(cwd: &str) -> Option<GitInfo> {
    let (toplevel, common, branch) = rev_parse(cwd).await?;
    let common = PathBuf::from(common.unwrap_or_else(|| format!("{toplevel}/.git")));
    let main_root = if common.file_name().and_then(|n| n.to_str()) == Some(".git") {
        common
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| toplevel.clone())
    } else {
        common.to_string_lossy().into_owned()
    };
    let branch = branch.filter(|b| b != "HEAD");
    let remote = git(cwd, &["remote", "get-url", "origin"]).await;
    Some(GitInfo {
        toplevel: canon(&toplevel),
        main_root: canon(&main_root),
        branch,
        remote,
    })
}

fn canon(p: &str) -> String {
    std::fs::canonicalize(p)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_else(|_| p.trim_end_matches('/').to_string())
}

/// `owner/name` from a GitHub remote URL (ssh, https, or ssh://).
pub fn parse_github_remote(url: &str) -> Option<(String, String)> {
    let u = url.trim();
    let rest = u
        .strip_prefix("git@github.com:")
        .or_else(|| u.strip_prefix("https://github.com/"))
        .or_else(|| u.strip_prefix("http://github.com/"))
        .or_else(|| u.strip_prefix("ssh://git@github.com/"))
        .or_else(|| u.strip_prefix("git://github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut it = rest.split('/');
    let owner = it.next()?.to_string();
    let name = it.next()?.to_string();
    if owner.is_empty() || name.is_empty() || it.next().is_some() {
        return None;
    }
    Some((owner, name))
}

/// The numeric GitHub repository id, via `gh api`. `None` offline or without `gh`.
pub async fn github_repo_id(owner: &str, name: &str) -> Option<u64> {
    crate::throttle::spawn_slot().await;
    let fut = Command::new("gh")
        .args(["api", &format!("repos/{owner}/{name}"), "--jq", ".id"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let out = tokio::time::timeout(Duration::from_secs(10), fut)
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubRef {
    pub owner: String,
    pub name: String,
    #[serde(default)]
    pub id: Option<u64>,
}

impl GithubRef {
    pub fn slug(&self) -> String {
        format!("{}/{}", self.owner, self.name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorktreeRef {
    pub branch: Option<String>,
    pub main_root: String,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SelfImprovementState {
    /// When the nightly per-project review last finished.
    pub last_review_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_review_note: String,
    /// Sessions whose findings were harvested, and when. A session is harvested at most once.
    #[serde(default)]
    pub harvested: BTreeMap<String, DateTime<Utc>>,
    /// Sessions closed with a harvest request that has not been collected yet.
    #[serde(default)]
    pub pending: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueRef {
    pub at: DateTime<Utc>,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub kind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpawnRef {
    pub at: DateTime<Utc>,
    pub worktree: String,
    pub branch: String,
    pub task: String,
    pub pane_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectRecord {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub github: Option<GithubRef>,
    /// Main worktree roots: one per clone of the repository on this machine.
    #[serde(default)]
    pub roots: Vec<String>,
    /// Linked worktrees, keyed by path.
    #[serde(default)]
    pub worktrees: BTreeMap<String, WorktreeRef>,
    #[serde(default)]
    pub registered: bool,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
    #[serde(default)]
    pub self_improvement: SelfImprovementState,
    #[serde(default)]
    pub issues: Vec<IssueRef>,
    #[serde(default)]
    pub spawned: Vec<SpawnRef>,
    /// PRs opened by agent sessions (detected in transcripts) and labelled `agent` on GitHub.
    #[serde(default)]
    pub agent_prs: Vec<AgentPr>,
    /// Directory under self-improvement/projects/, fixed when the project is first seen so a
    /// rename does not move its notes (`owner__name`, or the checkout's directory name).
    #[serde(default)]
    pub wiki_dir: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentPr {
    pub number: u64,
    pub url: String,
    pub session: String,
    pub provider: String,
    pub at: DateTime<Utc>,
    pub labeled: bool,
}

impl ProjectRecord {
    /// This project's directory under self-improvement/projects/.
    pub fn si_dir(&self) -> String {
        if !self.wiki_dir.is_empty() {
            return self.wiki_dir.clone();
        }
        safe_name(&match &self.github {
            Some(g) => format!("{}__{}", g.owner, g.name),
            None => self.name.clone(),
        })
    }

    pub fn file_name(&self) -> String {
        format!("{}.json", safe_name(&self.key))
    }

    /// Every directory that belongs to the project: roots, then worktrees.
    pub fn paths(&self) -> Vec<String> {
        let mut v = self.roots.clone();
        v.extend(self.worktrees.keys().cloned());
        v
    }

    /// Whether `path` is inside one of the project's roots or worktrees.
    pub fn contains(&self, path: &str) -> bool {
        self.paths().iter().any(|r| is_under(path, r))
    }

    pub fn primary_root(&self) -> Option<&str> {
        self.roots
            .iter()
            .find(|r| Path::new(r).exists())
            .or(self.roots.first())
            .map(String::as_str)
    }
}

pub fn is_under(path: &str, root: &str) -> bool {
    let root = root.trim_end_matches('/');
    path == root || path.starts_with(&format!("{root}/"))
}

pub fn safe_name(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The key a project gets when first created. Matching later uses id, slug and roots.
pub fn project_key(github: Option<&GithubRef>, main_root: &str) -> String {
    match github {
        Some(GithubRef { id: Some(id), .. }) => format!("gh-{id}"),
        Some(g) => format!("github.com/{}", g.slug().to_lowercase()),
        None => format!("path:{main_root}"),
    }
}

#[derive(Debug, Default)]
pub struct Projects {
    dir: PathBuf,
    pub map: HashMap<String, ProjectRecord>,
}

impl Projects {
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
                .and_then(|t| serde_json::from_str::<ProjectRecord>(&t).map_err(Into::into))
            {
                Ok(r) => {
                    map.insert(r.key.clone(), r);
                }
                Err(err) => tracing::warn!("skip project file {}: {err:#}", p.display()),
            }
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            map,
        })
    }

    pub fn save(&self, key: &str) -> Result<()> {
        let Some(r) = self.map.get(key) else {
            return Ok(());
        };
        let path = self.dir.join(r.file_name());
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(r)?)
            .with_context(|| format!("write {}", tmp.display()))?;
        std::fs::rename(&tmp, &path)?;
        Ok(())
    }

    /// The existing project this repository belongs to: same GitHub id, same slug, or same root.
    pub fn find_match(&self, github: Option<&GithubRef>, main_root: &str) -> Option<String> {
        if let Some(GithubRef { id: Some(id), .. }) = github {
            if let Some(r) = self
                .map
                .values()
                .find(|r| r.github.as_ref().and_then(|g| g.id) == Some(*id))
            {
                return Some(r.key.clone());
            }
        }
        if let Some(g) = github {
            let slug = g.slug().to_lowercase();
            if let Some(r) = self.map.values().find(|r| {
                r.github
                    .as_ref()
                    .map(|x| x.slug().to_lowercase() == slug)
                    .unwrap_or(false)
            }) {
                return Some(r.key.clone());
            }
        }
        self.map
            .values()
            .find(|r| r.roots.iter().any(|x| x == main_root))
            .map(|r| r.key.clone())
    }

    /// Fold what git said about a directory into the project book. Returns the project key.
    pub fn upsert(
        &mut self,
        info: &GitInfo,
        github: Option<GithubRef>,
        now: DateTime<Utc>,
    ) -> String {
        let key = self
            .find_match(github.as_ref(), &info.main_root)
            .unwrap_or_else(|| project_key(github.as_ref(), &info.main_root));
        let r = self
            .map
            .entry(key.clone())
            .or_insert_with(|| ProjectRecord {
                key: key.clone(),
                name: github.as_ref().map(|g| g.slug()).unwrap_or_else(|| {
                    Path::new(&info.main_root)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| info.main_root.clone())
                }),
                github: None,
                roots: vec![],
                worktrees: BTreeMap::new(),
                registered: false,
                first_seen: now,
                last_seen: now,
                self_improvement: SelfImprovementState::default(),
                issues: vec![],
                spawned: vec![],
                agent_prs: vec![],
                wiki_dir: String::new(),
            });
        match (&mut r.github, github) {
            (None, Some(g)) => r.github = Some(g),
            (Some(have), Some(g)) => {
                if have.id.is_none() {
                    have.id = g.id;
                }
                // A rename keeps the id; follow the new slug.
                have.owner = g.owner;
                have.name = g.name;
            }
            _ => {}
        }
        if !r.roots.contains(&info.main_root) {
            r.roots.push(info.main_root.clone());
        }
        if info.is_linked_worktree() {
            let w = r
                .worktrees
                .entry(info.toplevel.clone())
                .or_insert_with(|| WorktreeRef {
                    branch: info.branch.clone(),
                    main_root: info.main_root.clone(),
                    first_seen: now,
                    last_seen: now,
                });
            w.last_seen = now;
            if info.branch.is_some() {
                w.branch = info.branch.clone();
            }
        }
        if r.wiki_dir.is_empty() {
            r.wiki_dir = r.si_dir();
        }
        r.last_seen = now;
        key
    }

    /// The project a path belongs to, by longest matching root or worktree.
    pub fn lookup_path(&self, path: &str) -> Option<String> {
        self.map
            .values()
            .flat_map(|r| r.paths().into_iter().map(move |p| (p, &r.key)))
            .filter(|(p, _)| is_under(path, p))
            .max_by_key(|(p, _)| p.len())
            .map(|(_, k)| k.clone())
    }

    /// Resolve a user/agent reference: exact key, `owner/name`, name fragment, or a path.
    pub fn resolve(&self, needle: &str) -> Option<String> {
        let n = needle.trim();
        if n.is_empty() {
            return None;
        }
        if self.map.contains_key(n) {
            return Some(n.into());
        }
        let low = n.to_lowercase();
        if let Some(r) = self.map.values().find(|r| {
            r.github
                .as_ref()
                .map(|g| g.slug().to_lowercase() == low)
                .unwrap_or(false)
                || r.name.to_lowercase() == low
        }) {
            return Some(r.key.clone());
        }
        if n.starts_with('/') || n.starts_with('~') {
            let p = expand_tilde(n);
            return self.lookup_path(&canon(&p));
        }
        let mut hits: Vec<&ProjectRecord> = self
            .map
            .values()
            .filter(|r| r.name.to_lowercase().contains(&low) || r.key.contains(n))
            .collect();
        hits.sort_by_key(|r| r.name.len());
        hits.first().map(|r| r.key.clone())
    }

    pub fn sorted(&self) -> Vec<&ProjectRecord> {
        let mut v: Vec<_> = self.map.values().collect();
        v.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        v
    }
}

pub fn expand_tilde(p: &str) -> String {
    match p.strip_prefix("~/") {
        Some(rest) => dirs::home_dir()
            .map(|h| h.join(rest).to_string_lossy().into_owned())
            .unwrap_or_else(|| p.into()),
        None => p.into(),
    }
}

/// Resolve a directory to its project and record it. Network (`gh`) is only consulted when the
/// project is new or still lacks its id.
pub async fn resolve_dir(
    book: &tokio::sync::RwLock<Projects>,
    cwd: &str,
) -> Option<(String, GitInfo)> {
    let info = git_info(cwd).await?;
    let gh = info.remote.as_deref().and_then(parse_github_remote);
    let needs_id = match &gh {
        Some((o, n)) => {
            let b = book.read().await;
            let slug = format!("{o}/{n}").to_lowercase();
            !b.map.values().any(|r| {
                r.github
                    .as_ref()
                    .map(|g| g.slug().to_lowercase() == slug && g.id.is_some())
                    .unwrap_or(false)
            })
        }
        None => false,
    };
    let id = match (&gh, needs_id) {
        (Some((o, n)), true) => github_repo_id(o, n).await,
        _ => None,
    };
    let github = gh.map(|(owner, name)| GithubRef { owner, name, id });
    let mut b = book.write().await;
    let key = b.upsert(&info, github, Utc::now());
    let _ = b.save(&key);
    Some((key, info))
}

// ---- transcripts --------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptInfo {
    pub provider: String,
    pub path: String,
    pub session_id: String,
    pub modified: DateTime<Utc>,
    pub bytes: u64,
    pub first_prompt: String,
}

/// Where Claude Code keeps per-directory transcripts (`ITERM_ORCHESTRATOR_CLAUDE_PROJECTS` overrides).
pub fn claude_projects_dir() -> PathBuf {
    std::env::var("ITERM_ORCHESTRATOR_CLAUDE_PROJECTS")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            dirs::home_dir()
                .unwrap_or_default()
                .join(".claude/projects")
        })
}

/// Claude Code's directory name for a cwd: every non-alphanumeric character becomes `-`.
pub fn claude_slug(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn first_user_text(path: &Path) -> String {
    use std::io::{BufRead, BufReader};
    let Ok(f) = std::fs::File::open(path) else {
        return String::new();
    };
    for line in BufReader::new(f).lines().take(400).map_while(Result::ok) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else {
            continue;
        };
        let text = match v.get("type").and_then(|t| t.as_str()) {
            Some("user") => match v.pointer("/message/content") {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(serde_json::Value::Array(items)) => items
                    .iter()
                    .filter_map(|i| i.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join(" "),
                _ => continue,
            },
            // codex rollout: {"type":"response_item","payload":{"type":"message","role":"user",...}}
            Some("response_item")
                if v.pointer("/payload/role").and_then(|r| r.as_str()) == Some("user") =>
            {
                v.pointer("/payload/content")
                    .and_then(|c| c.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|i| i.get("text").and_then(|t| t.as_str()))
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default()
            }
            _ => continue,
        };
        let t = text.trim();
        if t.is_empty() || t.starts_with('<') {
            continue;
        }
        return t.chars().take(200).collect();
    }
    String::new()
}

fn info_for(provider: &str, path: &Path) -> Option<TranscriptInfo> {
    let meta = std::fs::metadata(path).ok()?;
    let modified: DateTime<Utc> = meta.modified().ok()?.into();
    Some(TranscriptInfo {
        provider: provider.into(),
        path: path.to_string_lossy().into_owned(),
        session_id: path.file_stem()?.to_string_lossy().into_owned(),
        modified,
        bytes: meta.len(),
        first_prompt: first_user_text(path),
    })
}

/// Every transcript of every session that ran in one of the project's directories (including
/// subdirectories and worktrees), newest first. Covers sessions the daemon never saw.
pub fn project_transcripts(p: &ProjectRecord, since: Option<DateTime<Utc>>) -> Vec<TranscriptInfo> {
    let mut out = Vec::new();
    let slugs: Vec<String> = p.paths().iter().map(|x| claude_slug(x)).collect();
    if let Ok(rd) = std::fs::read_dir(claude_projects_dir()) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let exact = slugs.contains(&name);
            // The slug flattens '/' and '-', so a prefix also matches sibling repositories
            // (`/r/app-other`); those are confirmed by the cwd recorded in the transcript.
            let prefix = !exact && slugs.iter().any(|s| name.starts_with(&format!("{s}-")));
            if !exact && !prefix {
                continue;
            }
            if let Ok(files) = std::fs::read_dir(e.path()) {
                for f in files.flatten() {
                    let fp = f.path();
                    if fp.extension().and_then(|x| x.to_str()) != Some("jsonl") {
                        continue;
                    }
                    if prefix && !claude_cwd(&fp).map(|c| p.contains(&c)).unwrap_or(false) {
                        continue;
                    }
                    if let Some(i) = info_for("claude", &fp) {
                        out.push(i);
                    }
                }
            }
        }
    }
    // Codex: its own thread index (titles, first messages, desktop/IDE threads included), in
    // ~/.codex and in any `.codex` home of the project's roots and worktrees.
    let cutoff = since.unwrap_or_else(|| Utc::now() - chrono::Duration::days(60));
    out.extend(codex_transcripts(
        p,
        &crate::codex::codex_homes(&p.paths()),
        cutoff,
    ));
    if let Some(s) = since {
        out.retain(|t| t.modified >= s);
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

/// The project's Codex threads found in `homes`.
fn codex_transcripts(
    p: &ProjectRecord,
    homes: &[PathBuf],
    cutoff: DateTime<Utc>,
) -> Vec<TranscriptInfo> {
    let mut out = Vec::new();
    for t in crate::codex::user_threads_in(homes, cutoff) {
        if !p.contains(&t.cwd) {
            continue;
        }
        let bytes = std::fs::metadata(&t.rollout_path)
            .map(|m| m.len())
            .unwrap_or(0);
        let first = if t.first_user_message.is_empty() {
            t.title.clone()
        } else {
            t.first_user_message.clone()
        };
        out.push(TranscriptInfo {
            provider: "codex".into(),
            path: t.rollout_path,
            session_id: t.id,
            modified: t.updated,
            bytes,
            first_prompt: first.chars().take(200).collect(),
        });
    }
    out
}

/// The `cwd` Claude Code records on its transcript lines.
fn claude_cwd(path: &Path) -> Option<String> {
    use std::io::{BufRead, BufReader};
    let f = std::fs::File::open(path).ok()?;
    BufReader::new(f)
        .lines()
        .take(50)
        .map_while(Result::ok)
        .find_map(|l| {
            serde_json::from_str::<serde_json::Value>(&l)
                .ok()?
                .get("cwd")?
                .as_str()
                .map(String::from)
        })
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchHit {
    pub session_id: String,
    pub path: String,
    pub modified: DateTime<Utc>,
    pub snippet: String,
}

/// Case-insensitive search over a project's transcripts. Returns at most `limit` hits, newest
/// transcripts first, one snippet per matching line.
pub fn search_transcripts(ts: &[TranscriptInfo], query: &str, limit: usize) -> Vec<SearchHit> {
    use std::io::{BufRead, BufReader};
    let q = query.to_lowercase();
    let mut hits = Vec::new();
    if q.is_empty() {
        return hits;
    }
    for t in ts {
        let Ok(f) = std::fs::File::open(&t.path) else {
            continue;
        };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            let low = line.to_lowercase();
            let Some(at) = low.find(&q) else {
                continue;
            };
            let start = low[..at]
                .char_indices()
                .rev()
                .nth(120)
                .map(|(i, _)| i)
                .unwrap_or(0);
            let snippet: String = line[start..].chars().take(320).collect();
            hits.push(SearchHit {
                session_id: t.session_id.clone(),
                path: t.path.clone(),
                modified: t.modified,
                snippet,
            });
            if hits.len() >= limit {
                return hits;
            }
        }
    }
    hits
}

// ---- spawning agents in worktrees ---------------------------------------------------------

pub fn sanitize_branch(b: &str) -> String {
    let s: String = b
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    s.trim_matches(['-', '/', '.']).to_string()
}

/// `<root>-worktrees/<branch>` next to the main checkout.
pub fn worktree_path(root: &str, branch: &str) -> String {
    format!(
        "{}-worktrees/{}",
        root.trim_end_matches('/'),
        branch.replace('/', "-")
    )
}

/// Create a worktree for `branch` (new, off the default branch) or for PR `pr`, and return its path.
pub async fn add_worktree(root: &str, branch: &str, pr: Option<u64>) -> Result<String> {
    let _ = git(root, &["fetch", "--quiet", "origin"]).await;
    let (branch, base) = match pr {
        Some(n) => {
            let local = format!("pr-{n}");
            run_git(
                root,
                &["fetch", "origin", &format!("pull/{n}/head:{local}")],
            )
            .await?;
            (local, None)
        }
        None => {
            let base = git(
                root,
                &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
            )
            .await
            .unwrap_or_else(|| "HEAD".into());
            (sanitize_branch(branch), Some(base))
        }
    };
    let path = worktree_path(root, &branch);
    if Path::new(&path).exists() {
        return Ok(path);
    }
    match base {
        Some(base) => run_git(root, &["worktree", "add", "-b", &branch, &path, &base]).await?,
        None => run_git(root, &["worktree", "add", &path, &branch]).await?,
    }
    Ok(path)
}

async fn run_git(dir: &str, args: &[&str]) -> Result<()> {
    crate::throttle::spawn_slot().await;
    let out = tokio::time::timeout(
        Duration::from_secs(60),
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("git {} timed out", args.join(" ")))?
    .context("spawn git")?;
    if out.status.success() {
        Ok(())
    } else {
        anyhow::bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh_git(dir: &std::path::Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?}");
    }

    #[tokio::test]
    async fn git_info_from_one_rev_parse_covers_worktrees_and_unborn_branches() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("repo");
        std::fs::create_dir_all(&main).unwrap();
        sh_git(&main, &["init", "-q"]);
        // Unborn branch: `--abbrev-ref HEAD` fails, the fallback still finds the repository.
        let unborn = git_info(main.to_str().unwrap()).await.unwrap();
        assert_eq!(unborn.toplevel, canon(main.to_str().unwrap()));
        assert_eq!(unborn.main_root, unborn.toplevel);
        assert_eq!(unborn.branch, None);
        sh_git(&main, &["commit", "-q", "--allow-empty", "-m", "c"]);
        sh_git(
            &main,
            &["remote", "add", "origin", "git@github.com:o/r.git"],
        );
        let info = git_info(main.to_str().unwrap()).await.unwrap();
        assert_eq!(info.branch.as_deref(), Some("main"));
        assert_eq!(info.remote.as_deref(), Some("git@github.com:o/r.git"));
        assert!(!info.is_linked_worktree());
        let wt = tmp.path().join("wt");
        sh_git(
            &main,
            &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
        );
        let linked = git_info(wt.to_str().unwrap()).await.unwrap();
        assert_eq!(linked.toplevel, canon(wt.to_str().unwrap()));
        assert_eq!(linked.main_root, info.toplevel);
        assert_eq!(linked.branch.as_deref(), Some("feat"));
        assert!(linked.is_linked_worktree());
        // Outside any repository.
        assert!(git_info(tmp.path().to_str().unwrap()).await.is_none());
    }

    #[test]
    fn parses_github_remotes() {
        let want = Some(("haydenrear".to_string(), "iterm-orchestrator".to_string()));
        assert_eq!(
            parse_github_remote("git@github.com:haydenrear/iterm-orchestrator.git"),
            want
        );
        assert_eq!(
            parse_github_remote("https://github.com/haydenrear/iterm-orchestrator"),
            want
        );
        assert_eq!(
            parse_github_remote("ssh://git@github.com/haydenrear/iterm-orchestrator.git"),
            want
        );
        assert_eq!(parse_github_remote("https://gitlab.com/a/b.git"), None);
        assert_eq!(parse_github_remote("https://github.com/a"), None);
    }

    fn info(top: &str, main: &str, remote: Option<&str>) -> GitInfo {
        GitInfo {
            toplevel: top.into(),
            main_root: main.into(),
            branch: Some("b".into()),
            remote: remote.map(String::from),
        }
    }

    fn gh(owner: &str, name: &str, id: Option<u64>) -> Option<GithubRef> {
        Some(GithubRef {
            owner: owner.into(),
            name: name.into(),
            id,
        })
    }

    #[test]
    fn dedupes_clones_worktrees_and_renames() {
        let dir = tempfile::tempdir().unwrap();
        let mut b = Projects::load(dir.path()).unwrap();
        let now = Utc::now();
        let k1 = b.upsert(
            &info("/r/app", "/r/app", None),
            gh("acme", "app", None),
            now,
        );
        assert_eq!(k1, "github.com/acme/app");
        // a linked worktree of the same clone
        let k2 = b.upsert(
            &info("/r/app-worktrees/x", "/r/app", None),
            gh("acme", "app", None),
            now,
        );
        // a second clone, resolved with an id this time
        let k3 = b.upsert(
            &info("/other/app", "/other/app", None),
            gh("Acme", "App", Some(7)),
            now,
        );
        // the repository renamed: same id, new slug
        let k4 = b.upsert(
            &info("/r/app", "/r/app", None),
            gh("acme", "app2", Some(7)),
            now,
        );
        assert!(k1 == k2 && k2 == k3 && k3 == k4);
        assert_eq!(b.map.len(), 1);
        let p = &b.map[&k1];
        assert_eq!(
            p.roots,
            vec!["/r/app".to_string(), "/other/app".to_string()]
        );
        assert!(p.worktrees.contains_key("/r/app-worktrees/x"));
        assert_eq!(p.github.as_ref().unwrap().id, Some(7));
        assert_eq!(
            p.si_dir(),
            "acme__app",
            "the wiki dir stays put across the rename"
        );
        assert_eq!(b.lookup_path("/r/app-worktrees/x/src"), Some(k1.clone()));
        assert_eq!(b.lookup_path("/r/application"), None);
        assert_eq!(b.resolve("acme/app2"), Some(k1.clone()));
        // a repo without a GitHub remote is keyed by its path
        let k5 = b.upsert(&info("/r/local", "/r/local", None), None, now);
        assert_eq!(k5, "path:/r/local");
        b.save(&k1).unwrap();
        assert_eq!(Projects::load(dir.path()).unwrap().map.len(), 1);
    }

    #[test]
    fn finds_and_searches_project_transcripts() {
        let claude = tempfile::tempdir().unwrap();
        std::env::set_var("ITERM_ORCHESTRATOR_CLAUDE_PROJECTS", claude.path());
        std::env::set_var(
            "ITERM_ORCHESTRATOR_CODEX_SESSIONS",
            claude.path().join("none"),
        );
        let d = claude.path().join(claude_slug("/r/app-worktrees/x"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("s1.jsonl"),
            "{\"type\":\"user\",\"cwd\":\"/r/app-worktrees/x\",\"message\":{\"content\":\"fix the flaky login test\"}}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"Opened PR #12\"}]}}\n",
        )
        .unwrap();
        std::fs::create_dir_all(claude.path().join(claude_slug("/r/other"))).unwrap();
        // a subdirectory of the root is included; a sibling repo sharing the prefix is not
        for (dir, cwd) in [
            ("/r/app/sub", "/r/app/sub"),
            ("/r/app-other", "/r/app-other"),
        ] {
            let d = claude.path().join(claude_slug(dir));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("x.jsonl"),
                format!(
                    "{{\"type\":\"user\",\"cwd\":\"{cwd}\",\"message\":{{\"content\":\"hi\"}}}}\n"
                ),
            )
            .unwrap();
        }
        let now = Utc::now();
        let mut p = ProjectRecord {
            key: "k".into(),
            name: "app".into(),
            github: None,
            roots: vec!["/r/app".into()],
            worktrees: BTreeMap::new(),
            registered: true,
            first_seen: now,
            last_seen: now,
            self_improvement: Default::default(),
            issues: vec![],
            spawned: vec![],
            agent_prs: vec![],
            wiki_dir: String::new(),
        };
        let only_sub = project_transcripts(&p, None);
        assert_eq!(only_sub.len(), 1, "{only_sub:?}");
        assert!(only_sub[0].path.contains(&claude_slug("/r/app/sub")));
        p.worktrees.insert(
            "/r/app-worktrees/x".into(),
            WorktreeRef {
                branch: None,
                main_root: "/r/app".into(),
                first_seen: now,
                last_seen: now,
            },
        );
        let ts: Vec<_> = project_transcripts(&p, None)
            .into_iter()
            .filter(|t| t.session_id == "s1")
            .collect();
        assert_eq!(ts.len(), 1);
        assert_eq!(ts[0].first_prompt, "fix the flaky login test");
        let hits = search_transcripts(&ts, "pr #12", 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].session_id, "s1");
    }

    #[test]
    fn project_transcripts_include_a_worktree_codex_home() {
        let d = tempfile::tempdir().unwrap();
        let default = d.path().join("home/.codex");
        std::fs::create_dir_all(&default).unwrap();
        let root = d.path().join("app");
        let wt = d.path().join("app-epic-10");
        let wt_s = wt.to_string_lossy().into_owned();
        let id = "01a198e7-5a62-7c93-a8fd-aa3dc987af7c";
        let rollout = wt.join(".codex/sessions/2026/11/01");
        std::fs::create_dir_all(&rollout).unwrap();
        let rollout = rollout.join(format!("rollout-2026-11-01T15-57-41-{id}.jsonl"));
        let meta = serde_json::json!({"type": "session_meta", "payload": {"id": id,
            "session_id": id, "cwd": wt_s, "thread_source": "user"}});
        let user = serde_json::json!({"type": "response_item", "payload": {"type": "message",
            "role": "user", "content": [{"type": "input_text", "text": "dispatch wave 3"}]}});
        std::fs::write(&rollout, format!("{meta}\n{user}\n")).unwrap();
        let now = Utc::now();
        let mut p = ProjectRecord {
            key: "k".into(),
            name: "app".into(),
            github: None,
            roots: vec![root.to_string_lossy().into_owned()],
            worktrees: BTreeMap::new(),
            registered: true,
            first_seen: now,
            last_seen: now,
            self_improvement: Default::default(),
            issues: vec![],
            spawned: vec![],
            agent_prs: vec![],
            wiki_dir: String::new(),
        };
        p.worktrees.insert(
            wt_s.clone(),
            WorktreeRef {
                branch: None,
                main_root: root.to_string_lossy().into_owned(),
                first_seen: now,
                last_seen: now,
            },
        );
        let cutoff = now - chrono::Duration::days(1);
        let homes = crate::codex::homes_from(default, &p.paths(), vec![]);
        assert_eq!(homes[1..], [wt.join(".codex")], "{homes:?}");
        let ts = codex_transcripts(&p, &homes, cutoff);
        assert_eq!(ts.len(), 1, "{ts:?}");
        assert_eq!(ts[0].session_id, id);
        assert_eq!(ts[0].path, rollout.to_string_lossy());
        assert!(search_transcripts(&ts, "wave 3", 5).len() == 1);
    }

    #[test]
    fn worktree_paths_and_branches() {
        assert_eq!(
            sanitize_branch(" fix: login/flaky test "),
            "fix--login/flaky-test"
        );
        assert_eq!(
            worktree_path("/r/app/", "feat/x"),
            "/r/app-worktrees/feat-x"
        );
    }
}
