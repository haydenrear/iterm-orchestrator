//! The orchestrator agent: a Claude Code (or Codex) session run from `~/.iterm-orchestrator` with
//! the iterm-orchestrator MCP tools. Interactive (`iterm-orchestrator agent`, one persistent
//! session) or headless (`agent --once --task ...`, the scheduled runs, `agent_now` actions):
//! headless runs start fresh, are serialized, and may edit files only inside the workspace.
//!
//! Also here: `query_session`, which asks an existing agent session a question in a fork
//! (`claude -p --resume <id> --fork-session`) so the original conversation is not disturbed.

use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;

use crate::config::{home_dir, Config};
use crate::iterm::Iterm;
use crate::session::SessionRecord;

/// One headless agent run at a time, across schedules and actions.
static RUN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
// Tab mutations are short; attaching must not wait for a scheduled turn to finish.
static REMOTE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Where to save a new persistent session id, and the id.
pub type SessionSave = Option<(PathBuf, String)>;

/// What a headless run gets beyond the task.
#[derive(Debug, Clone, Default)]
pub struct RunOpts {
    /// Extra directories the agent may read (project roots for a project review).
    pub add_dirs: Vec<String>,
    /// Name of the schedule or action, exported as `ITERM_ORCHESTRATOR_RUN`.
    pub label: String,
    /// Overrides `agent.model` for this run (a schedule's `model`).
    pub model: Option<String>,
}

/// Directories every headless run may read: each tracked project's roots and worktrees, Claude
/// Code's transcripts and Codex's sessions. Edits stay confined to ~/.iterm-orchestrator.
pub fn read_dirs() -> Vec<String> {
    let mut v: Vec<String> = crate::project::Projects::load(&Config::projects_dir())
        .map(|b| b.map.values().flat_map(|p| p.paths()).collect())
        .unwrap_or_default();
    v.push(
        crate::project::claude_projects_dir()
            .to_string_lossy()
            .into_owned(),
    );
    let dirs = v.clone();
    v.extend(
        crate::codex::codex_homes(&dirs)
            .into_iter()
            .map(|h| h.join("sessions").to_string_lossy().into_owned()),
    );
    v.retain(|d| std::path::Path::new(d).is_dir());
    v.sort();
    v.dedup();
    v
}

/// Pre-approved tools, as one comma-separated argument (a variadic flag must not swallow the
/// prompt that follows it).
pub fn claude_allowed_tools(cfg: &Config) -> String {
    std::iter::once("mcp__iterm-orchestrator".to_string())
        .chain(cfg.agent.allowed_tools.iter().cloned())
        .collect::<Vec<_>>()
        .join(",")
}

/// The run's `--add-dir` folders that Claude Code already trusts, and the ones left out (#35).
/// The daemon never grants trust itself: each folder left out is logged and recorded once here
/// for the user to trust by hand.
pub fn trusted_add_dirs(opts: &RunOpts) -> (Vec<String>, Vec<String>) {
    let (keep, skipped) =
        crate::trust::partition_live(opts.add_dirs.iter().cloned().chain(read_dirs()));
    for d in &skipped {
        tracing::info!(run = %opts.label, dir = %d, "--add-dir skipped: Claude Code has not trusted it");
    }
    if !skipped.is_empty() {
        if let Ok(store) = crate::state::Store::open(&Config::db_path()) {
            let _ = store.event(
                "untrusted_add_dirs",
                None,
                &format!("{}: {}", opts.label, skipped.join(", ")),
            );
        }
    }
    (keep, skipped)
}

/// Flags shared by headless and Remote Control sessions: MCP, model, effort, permissions, dirs.
/// Returns the `--add-dir` folders left out because Claude Code has not trusted them.
fn claude_session_flags(
    c: &mut Command,
    cfg: &Config,
    opts: &RunOpts,
    mcp: &std::path::Path,
) -> Vec<String> {
    c.arg("--mcp-config").arg(mcp).arg("--strict-mcp-config");
    if !cfg.agent.permission_mode.is_empty() {
        c.arg("--permission-mode").arg(&cfg.agent.permission_mode);
    }
    let (keep, skipped) = trusted_add_dirs(opts);
    for d in keep {
        c.arg("--add-dir").arg(d);
    }
    c.arg("--allowedTools").arg(claude_allowed_tools(cfg));
    if !cfg.agent.effort.is_empty() {
        c.arg("--effort").arg(&cfg.agent.effort);
    }
    if let Some(m) = opts.model.as_ref().or(cfg.agent.model.as_ref()) {
        c.arg("--model").arg(m);
    }
    skipped
}

/// Drop the environment a parent Claude Code session leaves behind (`CLAUDECODE`,
/// `CLAUDE_CODE_*`, notably `CLAUDE_CODE_CHILD_SESSION`, which turns transcript saving off), and
/// the tab id (`ITERM_SESSION_ID`): what the daemon starts does not run in that tab, and its hooks
/// must not land there.
pub fn clean_claude_env(c: &mut Command) {
    for (k, _) in std::env::vars() {
        if inherited_from_a_session(&k) {
            c.env_remove(k);
        }
    }
}

/// The same for a std::process::Command (the detached daemon started by `ensure`).
pub fn clean_claude_env_std(c: &mut std::process::Command) {
    for (k, _) in std::env::vars() {
        if inherited_from_a_session(&k) {
            c.env_remove(k);
        }
    }
}

fn inherited_from_a_session(k: &str) -> bool {
    k == "CLAUDECODE" || k.starts_with("CLAUDE_CODE") || k == "ITERM_SESSION_ID"
}

/// Native Claude installs update independently of package-manager copies. launchd's PATH
/// used to select an obsolete Homebrew copy even after `claude update` succeeded.
pub fn claude_bin() -> PathBuf {
    let native = dirs::home_dir()
        .unwrap_or_default()
        .join(".local/bin/claude");
    if native.is_file() {
        native
    } else {
        PathBuf::from("claude")
    }
}

fn iterm_orchestrator_bin() -> String {
    std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "iterm-orchestrator".into())
}

pub fn mcp_config_path() -> PathBuf {
    Config::agent_dir().join("mcp.json")
}

pub fn write_mcp_config() -> Result<PathBuf> {
    let path = mcp_config_path();
    std::fs::create_dir_all(path.parent().unwrap())?;
    let v = serde_json::json!({ "mcpServers": { "iterm-orchestrator": { "command": iterm_orchestrator_bin(), "args": ["mcp"], "env": { "ITERM_ORCHESTRATOR_HOME": home_dir() } } } });
    std::fs::write(&path, serde_json::to_string_pretty(&v)?)?;
    Ok(path)
}

fn session_file(provider: &str) -> PathBuf {
    Config::agent_dir().join(format!("{provider}.session"))
}

fn uuid_v4() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let p = std::process::id() as u128;
    let mut x = t ^ (p << 77) ^ (t.rotate_left(41));
    let mut bytes = [0u8; 16];
    for b in bytes.iter_mut() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *b = (x & 0xff) as u8;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let h: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}{}{}{}-{}{}-{}{}-{}{}-{}{}{}{}{}{}",
        h[0],
        h[1],
        h[2],
        h[3],
        h[4],
        h[5],
        h[6],
        h[7],
        h[8],
        h[9],
        h[10],
        h[11],
        h[12],
        h[13],
        h[14],
        h[15]
    )
}

/// Build the provider command. Interactive runs resume the persistent session; headless runs
/// (`task` set) start fresh with the task on stdin. The third value is the `--add-dir` folders
/// left out as untrusted.
pub fn build_command(
    cfg: &Config,
    task: Option<&str>,
    fresh: bool,
    opts: &RunOpts,
) -> Result<(Command, SessionSave, Vec<String>)> {
    let mcp = write_mcp_config()?;
    let home = home_dir();
    let provider = cfg.agent.provider.as_str();
    let mut save: Option<(PathBuf, String)> = None;
    let mut skipped = Vec::new();
    let once = task.is_some();
    let mut cmd = match provider {
        "claude" => {
            let mut c = Command::new(claude_bin());
            c.current_dir(&home);
            if once {
                c.arg("-p").arg("--output-format").arg("json");
                if cfg.agent.max_budget_usd_per_run > 0.0 {
                    c.arg("--max-budget-usd")
                        .arg(format!("{}", cfg.agent.max_budget_usd_per_run));
                }
                skipped = claude_session_flags(&mut c, cfg, opts, &mcp);
            } else {
                c.arg("--mcp-config").arg(&mcp).arg("--strict-mcp-config");
                if let Some(m) = opts.model.as_ref().or(cfg.agent.model.as_ref()) {
                    c.arg("--model").arg(m);
                }
            }
            if !once && cfg.agent.persistent_session {
                let sf = session_file("claude");
                match (fresh, std::fs::read_to_string(&sf)) {
                    (false, Ok(id)) if !id.trim().is_empty() => {
                        c.arg("--resume").arg(id.trim());
                    }
                    _ => {
                        let id = uuid_v4();
                        c.arg("--session-id").arg(&id);
                        save = Some((sf, id));
                    }
                }
            }
            c
        }
        "codex" => {
            let mut c = Command::new("codex");
            if once {
                c.arg("exec");
            }
            c.current_dir(&home)
                .arg("--cd")
                .arg(&home)
                .arg("-c")
                .arg(format!(
                    "mcp_servers.iterm-orchestrator.command={}",
                    json_str(&iterm_orchestrator_bin())
                ))
                .arg("-c")
                .arg("mcp_servers.iterm-orchestrator.args=[\"mcp\"]");
            if once {
                // Writes confined to ~/.iterm-orchestrator (the --cd workspace); reads anywhere.
                c.arg("-s")
                    .arg("workspace-write")
                    .arg("-c")
                    .arg("approval_policy=\"never\"")
                    .arg("--skip-git-repo-check");
            }
            if let Some(m) = opts.model.as_ref().or(cfg.agent.model.as_ref()) {
                c.arg("-m").arg(m);
            }
            if once {
                c.arg("-"); // prompt from stdin
            }
            c
        }
        "command" => {
            let (bin, args) = cfg
                .agent
                .command
                .split_first()
                .ok_or_else(|| anyhow!("agent.provider = \"command\" needs agent.command"))?;
            let mut c = Command::new(bin);
            c.args(args).current_dir(&home);
            c
        }
        other => {
            return Err(anyhow!(
                "agent.provider must be claude, codex or command, got {other}"
            ))
        }
    };
    clean_claude_env(&mut cmd);
    cmd.env("ITERM_ORCHESTRATOR_HOME", &home)
        .env("ITERM_ORCHESTRATOR_RUN", &opts.label);
    Ok((cmd, save, skipped))
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The interactive orchestrator agent in the foreground (persistent session).
pub async fn interactive(cfg: &Config, fresh: bool) -> Result<String> {
    let (mut cmd, save, _) = build_command(cfg, None, fresh, &RunOpts::default())?;
    if let Some((path, id)) = &save {
        std::fs::write(path, id)?;
    }
    let status = cmd
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .await
        .context("launch agent")?;
    Ok(format!("agent exited {status}"))
}

/// One headless run: fresh session, task on stdin, returns the agent's final text.
pub async fn run_once(
    cfg: &Config,
    task: &str,
    timeout_secs: u64,
    opts: &RunOpts,
) -> Result<String> {
    let _turn = RUN_LOCK.lock().await;
    let (mut cmd, _, skipped) = build_command(cfg, Some(task), true, opts)?;
    let task = format!(
        "{task}{}",
        crate::trust::skipped_note(&skipped).unwrap_or_default()
    );
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("launch agent")?;
    if let Some(mut w) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        w.write_all(task.as_bytes()).await?;
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(timeout_secs),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| anyhow!("agent timed out after {timeout_secs}s"))?
    .context("agent")?;
    if !out.status.success() {
        return Err(anyhow!(
            "agent exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    if let Some(cost) = total_cost(&stdout) {
        if let Ok(store) = crate::state::Store::open(&Config::db_path()) {
            let _ = store.event("agent_cost", None, &format!("{} {cost:.4}", opts.label));
        }
    }
    let denials = permission_denials(&stdout);
    if !denials.is_empty() {
        tracing::warn!(
            "agent run {}: {} permission denial(s)",
            opts.label,
            denials.len()
        );
        if let Ok(store) = crate::state::Store::open(&Config::db_path()) {
            for d in &denials {
                let _ = store.event(
                    "agent_permission_denied",
                    None,
                    &format!("{}: {d}", opts.label),
                );
            }
        }
    }
    Ok(crate::brain::extract_text(&stdout))
}

/// `total_cost_usd` from Claude Code's JSON result.
pub fn total_cost(stdout: &str) -> Option<f64> {
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).ok()?;
    let items: Vec<&serde_json::Value> = match &v {
        serde_json::Value::Array(a) => a.iter().collect(),
        other => vec![other],
    };
    items
        .into_iter()
        .rev()
        .find_map(|x| x.get("total_cost_usd")?.as_f64())
}

// ---- Remote Control sessions --------------------------------------------------------------

/// The live Remote Control session, persisted in `agent/live.json`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LiveSession {
    pub pid: u32,
    #[serde(default)]
    pub pane: Option<String>,
    pub session_id: String,
    pub name: String,
    pub label: String,
    pub started: chrono::DateTime<chrono::Utc>,
    pub transcript: String,
}

fn live_path() -> PathBuf {
    Config::agent_dir().join("live.json")
}

fn saved_session() -> Option<LiveSession> {
    serde_json::from_str(&std::fs::read_to_string(live_path()).ok()?).ok()
}

/// A saved pane id is ownership metadata, not evidence that the tab is still open.
pub async fn live_session<I: Iterm>(iterm: &I) -> Result<Option<LiveSession>> {
    let Some(s) = saved_session() else {
        return Ok(None);
    };
    let alive = match &s.pane {
        Some(pane) => iterm.list_sessions().await?.iter().any(|p| &p.id == pane),
        None => s.pid > 0 && process_alive(s.pid),
    };
    Ok(alive.then_some(s))
}

fn process_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Open one visible Remote Control tab, then retire the preceding orchestrator tabs.
/// Opening first preserves a usable session if iTerm cannot create the replacement.
async fn start_remote_tab<I: Iterm>(
    cfg: &Config,
    iterm: &I,
    task: &str,
    opts: &RunOpts,
) -> Result<LiveSession> {
    start_remote_tab_inner(cfg, iterm, task, opts, false).await
}

async fn start_remote_tab_inner<I: Iterm>(
    cfg: &Config,
    iterm: &I,
    task: &str,
    opts: &RunOpts,
    resume: bool,
) -> Result<LiveSession> {
    let previous = saved_session();
    let resume_id = previous
        .as_ref()
        .filter(|s| resume && std::path::Path::new(&s.transcript).is_file())
        .map(|s| s.session_id.clone());
    // A legacy hidden session must release its transcript before a visible resume.
    if resume_id.is_some() {
        if let Some(old) = read_live_legacy() {
            let group = format!("-{}", old.pid);
            let _ = Command::new("kill").args(["-TERM", &group]).status().await;
            for _ in 0..10 {
                if !process_alive(old.pid) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            }
            if process_alive(old.pid) {
                return Err(anyhow!("previous remote session has not stopped"));
            }
        }
    }
    let mcp = write_mcp_config()?;
    let home = home_dir();
    let runs = Config::agent_dir().join("runs");
    std::fs::create_dir_all(&runs)?;
    let stamp = chrono::Local::now();
    let session_id = resume_id.clone().unwrap_or_else(uuid_v4);
    let task_file = runs.join(format!(
        "{}-{}-{}.md",
        stamp.format("%Y%m%d-%H%M"),
        crate::project::safe_name(&opts.label),
        session_id
    ));
    let name = format!(
        "iterm-orchestrator {} {}",
        opts.label,
        stamp.format("%a %H:%M")
    );
    let prompt = format!(
        "Your task for this run is in {}. Read it and do it now. This session is open in the Claude app as \"{name}\": say so in your notification so the user can continue here.",
        task_file.display()
    );
    let mut c = Command::new(claude_bin());
    tracing::info!(binary = %claude_bin().display(), model = ?opts.model.as_ref().or(cfg.agent.model.as_ref()), "launch Remote Control tab");
    c.args(["--remote-control", &name, "-n", &name]);
    c.args([
        if resume_id.is_some() {
            "--resume"
        } else {
            "--session-id"
        },
        &session_id,
    ]);
    let skipped = claude_session_flags(&mut c, cfg, opts, &mcp);
    std::fs::write(
        &task_file,
        format!(
            "{task}{}",
            crate::trust::skipped_note(&skipped).unwrap_or_default()
        ),
    )?;
    c.arg("--").arg(&prompt);
    let mut parts = vec![
        "env".to_string(),
        "-u".into(),
        "CLAUDECODE".into(),
        "-u".into(),
        "CLAUDE_CODE_CHILD_SESSION".into(),
    ];
    for (key, _) in std::env::vars() {
        if key == "CLAUDECODE" || key.starts_with("CLAUDE_CODE") {
            parts.extend(["-u".into(), key]);
        }
    }
    parts.extend([
        format!("ITERM_ORCHESTRATOR_HOME={}", home.display()),
        format!("ITERM_ORCHESTRATOR_RUN={}", opts.label),
        c.as_std().get_program().to_string_lossy().into_owned(),
    ]);
    parts.extend(
        c.as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned()),
    );
    let command = parts
        .iter()
        .map(|a| crate::iterm::shell_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let pane = iterm
        .open_tab(&home.to_string_lossy(), &command, Some(&name))
        .await?;
    let transcript = crate::project::claude_projects_dir()
        .join(crate::project::claude_slug(&home.to_string_lossy()))
        .join(format!("{session_id}.jsonl"));
    let live = LiveSession {
        pid: 0,
        pane: Some(pane.clone()),
        session_id: session_id.clone(),
        name: name.clone(),
        label: opts.label.clone(),
        started: chrono::Utc::now(),
        transcript: transcript.to_string_lossy().into_owned(),
    };
    let legacy = read_live_legacy();
    let tmp = live_path().with_extension("json.tmp");
    let saved = std::fs::write(&tmp, serde_json::to_string_pretty(&live)?)
        .and_then(|_| std::fs::rename(&tmp, live_path()));
    if let Err(e) = saved {
        let _ = iterm.close_session(&pane).await;
        return Err(e.into());
    }

    // Ownership follows the persisted pane id, including when the user renames it.
    // Never infer permission to close a user's tab from its title.
    if let Some(old) = legacy {
        let group = format!("-{}", old.pid);
        let _ = Command::new("kill").args(["-TERM", &group]).status().await;
    }
    if let Some(old) = previous.and_then(|s| s.pane).filter(|id| id != &pane) {
        if iterm.list_sessions().await?.iter().any(|s| s.id == old) {
            if let Err(e) = iterm.close_session(&old).await {
                tracing::warn!("close previous orchestrator tab {old}: {e:#}");
            }
        }
    }
    Ok(live)
}

fn read_live_legacy() -> Option<LiveSession> {
    let s: LiveSession = serde_json::from_str(&std::fs::read_to_string(live_path()).ok()?).ok()?;
    (s.pane.is_none() && s.pid > 0 && process_alive(s.pid)).then_some(s)
}

const RESTORE_TASK: &str = "The orchestrator restarted or its tab closed. Read memory.md, then wait for the user. Do not send a rundown or notification; scheduled checks will run separately.";

/// Caller holds REMOTE_LOCK across the existence check and any creation.
async fn ensure_remote_tab_locked<I: Iterm>(cfg: &Config, iterm: &I) -> Result<LiveSession> {
    if let Some(live) = live_session(iterm).await?.filter(|s| s.pane.is_some()) {
        return Ok(live);
    }
    start_remote_tab_inner(
        cfg,
        iterm,
        RESTORE_TASK,
        &RunOpts {
            label: "agent".into(),
            ..Default::default()
        },
        true,
    )
    .await
}

/// On startup / after iTerm restarts, restore the remote entry point without running a rundown.
pub async fn ensure_remote_tab<I: Iterm>(cfg: &Config, iterm: &I) -> Result<()> {
    if cfg.agent.mode != "remote" || cfg.agent.provider != "claude" {
        return Ok(());
    }
    let _tabs = REMOTE_LOCK.lock().await;
    ensure_remote_tab_locked(cfg, iterm).await?;
    Ok(())
}

pub async fn attach_remote_tab<I: Iterm>(cfg: &Config, iterm: &I) -> Result<LiveSession> {
    let _tabs = REMOTE_LOCK.lock().await;
    let live = ensure_remote_tab_locked(cfg, iterm).await?;
    iterm
        .select_session(live.pane.as_deref().expect("visible remote tab"))
        .await?;
    Ok(live)
}

/// The tab stays open after its first turn for continuation from iTerm or the Claude app.
pub async fn run_remote<I: Iterm>(
    cfg: &Config,
    iterm: &I,
    task: &str,
    timeout_secs: u64,
    opts: &RunOpts,
) -> Result<String> {
    let _turn = RUN_LOCK.lock().await;
    let live = {
        let _tabs = REMOTE_LOCK.lock().await;
        start_remote_tab(cfg, iterm, task, opts).await?
    };
    let transcript = PathBuf::from(&live.transcript);
    let name = &live.name;
    // Done when the transcript has been quiet for 90 s after an assistant turn.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
    let ts = transcript.to_string_lossy().into_owned();
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        let quiet = std::fs::metadata(&transcript)
            .and_then(|m| m.modified())
            .map(|t| t.elapsed().map(|e| e.as_secs() >= 90).unwrap_or(false))
            .unwrap_or(false);
        let last = crate::hooks::last_assistant_message(&ts, 4 << 20);
        if let Some(error) = last
            .as_deref()
            .filter(|s| s.trim_start().starts_with("API Error:"))
        {
            return Err(anyhow!("{error} (see iTerm tab {name:?})"));
        }
        if quiet && last.is_some() {
            return Ok(format!(
                "{} (session \"{name}\" stays open in the Claude app)",
                last.unwrap_or_default()
            ));
        }
        if !iterm
            .list_sessions()
            .await?
            .iter()
            .any(|s| Some(&s.id) == live.pane.as_ref())
        {
            return Ok(last.unwrap_or_else(|| "session ended".into()));
        }
        if tokio::time::Instant::now() > deadline {
            return Ok(format!(
                "still working after {timeout_secs}s; continue it in the Claude app as \"{name}\""
            ));
        }
    }
}

/// `permission_denials` from Claude Code's JSON result: each denied tool call, one line each.
pub fn permission_denials(stdout: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(stdout.trim()) else {
        return vec![];
    };
    let results: Vec<&serde_json::Value> = match &v {
        serde_json::Value::Array(a) => a
            .iter()
            .filter(|x| x.get("type").and_then(|t| t.as_str()) == Some("result"))
            .collect(),
        other => vec![other],
    };
    results
        .into_iter()
        .filter_map(|r| r.get("permission_denials")?.as_array().cloned())
        .flatten()
        .map(|d| {
            let tool = d.get("tool_name").and_then(|t| t.as_str()).unwrap_or("?");
            let input = d
                .get("tool_input")
                .map(|i| i.to_string())
                .unwrap_or_default();
            format!("{tool} {}", input.chars().take(200).collect::<String>())
        })
        .collect()
}

/// Record a run in the ledger and the log.
pub fn log_run(kind: &str, task: &str, result: &Result<String>) {
    let detail = match result {
        Ok(a) => {
            tracing::info!(
                "{kind}: {}",
                a.lines().take(3).collect::<Vec<_>>().join(" / ")
            );
            format!("{}\n---\n{a}", task.chars().take(200).collect::<String>())
        }
        Err(e) => {
            tracing::warn!("{kind} failed: {e:#}");
            format!("FAILED: {e:#}")
        }
    };
    if let Ok(store) = crate::state::Store::open(&Config::db_path()) {
        let _ = store.event(kind, None, &detail);
    }
}

/// Fire-and-forget headless run from inside the daemon (actions with `mode = "agent_now"`).
pub fn spawn_once(cfg: Arc<Config>, task: String, label: String) {
    tokio::spawn(async move {
        let opts = RunOpts {
            label: label.clone(),
            ..Default::default()
        };
        let r = run_once(&cfg, &task, cfg.agent.timeout_secs, &opts).await;
        log_run(&format!("agent_run:{label}"), &task, &r);
        crate::selfimprove::commit(
            &Config::self_improvement_dir(),
            &format!("{label} {}", chrono::Local::now().format("%Y-%m-%d %H:%M")),
            cfg.self_improvement.remote.as_deref(),
        );
    });
}

/// Ask an agent session a question without disturbing it: Claude Code forks the conversation
/// (`--fork-session`), answers with no tools, and the original session is untouched.
pub async fn query_session(cfg: &Config, s: &SessionRecord, prompt: &str) -> Result<String> {
    let cwd = s
        .cwd
        .clone()
        .filter(|c| std::path::Path::new(c).is_dir())
        .unwrap_or_else(|| home_dir().to_string_lossy().into_owned());
    let mut cmd = if let Some((bin, args)) = cfg.agent.query_command.split_first() {
        let mut c = Command::new(bin);
        c.args(args);
        c
    } else {
        if s.id.starts_with("pane:") {
            return Err(anyhow!("session {} has no agent session id yet", s.id));
        }
        match s.provider.as_str() {
            "claude" => {
                let mut c = Command::new(claude_bin());
                c.args(["-p", "--resume", &s.id, "--fork-session", "--output-format", "json", "--tools", ""]);
                if let Some(m) = &cfg.agent.model {
                    c.args(["--model", m]);
                }
                c
            }
            // An ephemeral, read-only fork: nothing is saved and the original thread is untouched.
            "codex" => return query_codex(&cwd, &s.id, prompt).await,
            other => {
                return Err(anyhow!(
                    "query_session supports Claude Code and Codex sessions; {} is {other} (nudge its pane instead)",
                    s.id
                ))
            }
        }
    };
    clean_claude_env(&mut cmd);
    cmd.current_dir(&cwd)
        .env("ITERM_ORCHESTRATOR_SESSION", &s.id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().context("launch session query")?;
    if let Some(mut w) = child.stdin.take() {
        use tokio::io::AsyncWriteExt;
        w.write_all(prompt.as_bytes()).await?;
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(300),
        child.wait_with_output(),
    )
    .await
    .map_err(|_| anyhow!("session query timed out"))??;
    if !out.status.success() {
        return Err(anyhow!(
            "session query exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(crate::brain::extract_text(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

/// `codex exec fork` has no `--sandbox`; the sandbox belongs to the parent `exec` (codex-cli 0.164).
fn codex_fork_command(id: &str, out_file: &std::path::Path, prompt: &str) -> Command {
    let mut c = Command::new("codex");
    c.args([
        "exec",
        "-s",
        "read-only",
        "fork",
        id,
        "--ephemeral",
        "--skip-git-repo-check",
        "-o",
    ])
    .arg(out_file)
    .arg(prompt);
    c
}

async fn query_codex(cwd: &str, id: &str, prompt: &str) -> Result<String> {
    let out_file = std::env::temp_dir().join(format!("iterm-orchestrator-codex-{}.txt", uuid_v4()));
    let mut c = codex_fork_command(id, &out_file, prompt);
    c.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(300), c.output())
        .await
        .map_err(|_| anyhow!("codex fork timed out"))??;
    let answer = std::fs::read_to_string(&out_file).unwrap_or_default();
    let _ = std::fs::remove_file(&out_file);
    if !out.status.success() || answer.trim().is_empty() {
        return Err(anyhow!(
            "codex exec fork exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .join(" / ")
        ));
    }
    Ok(answer.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_shape() {
        let u = uuid_v4();
        assert_eq!(u.len(), 36);
        assert_eq!(u.chars().nth(14), Some('4'));
        assert_ne!(u, uuid_v4());
    }

    #[test]
    fn claude_commands() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("ITERM_ORCHESTRATOR_HOME", dir.path());
        let cfg = Config::default();
        let args = |c: &Command| -> Vec<String> {
            c.as_std()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let opts = RunOpts {
            add_dirs: vec!["/r/app".into()],
            label: "daily".into(),
            model: Some("claude-sonnet-5-5".into()),
        };
        let (once, save, skipped) = build_command(&cfg, Some("hello"), true, &opts).unwrap();
        let a = args(&once);
        assert!(a.contains(&"--mcp-config".to_string()) && a.contains(&"-p".to_string()));
        assert!(a.windows(2).any(|w| w == ["--model", "claude-sonnet-5-5"]));
        assert!(a.windows(2).any(|w| w == ["--permission-mode", "auto"]));
        assert!(a.windows(2).any(|w| w
            == [
                "--allowedTools",
                "mcp__iterm-orchestrator,Read,Glob,Grep,Edit,Write"
            ]));
        assert!(a.windows(2).any(|w| w == ["--max-budget-usd", "5"]));
        // A missing folder is never passed (and is not reported as untrusted either).
        assert!(!a.contains(&"/r/app".to_string()));
        assert!(!skipped.contains(&"/r/app".to_string()));
        // A trusted folder is passed; an untrusted repository is reported instead (#35).
        let cfgdir = tempfile::tempdir().unwrap();
        let base = std::fs::canonicalize(cfgdir.path()).unwrap();
        let (ok, bad) = (base.join("ok"), base.join("bad"));
        std::fs::create_dir_all(&ok).unwrap();
        std::fs::create_dir_all(bad.join(".git")).unwrap();
        let ok_s = ok.to_string_lossy().into_owned();
        let bad_s = bad.to_string_lossy().into_owned();
        std::fs::write(
            base.join(".claude.json"),
            serde_json::json!({"projects": {ok_s.clone(): {"hasTrustDialogAccepted": true}}})
                .to_string(),
        )
        .unwrap();
        std::env::set_var("CLAUDE_CONFIG_DIR", &base);
        let opts2 = RunOpts {
            add_dirs: vec![ok_s.clone(), bad_s.clone()],
            ..opts.clone()
        };
        let (cmd2, _, skipped2) = build_command(&cfg, Some("hello"), true, &opts2).unwrap();
        std::env::remove_var("CLAUDE_CONFIG_DIR");
        let a2 = args(&cmd2);
        assert!(a2.windows(2).any(|w| w == ["--add-dir", ok_s.as_str()]));
        assert!(!a2.contains(&bad_s));
        assert!(skipped2.contains(&bad_s));
        assert!(!a.contains(&"hello".to_string()), "the task goes on stdin");
        assert!(!a.contains(&"--session-id".to_string()) && save.is_none());
        let (inter, save, _) = build_command(&cfg, None, true, &RunOpts::default()).unwrap();
        assert!(args(&inter).contains(&"--session-id".to_string()));
        assert!(save.is_some());
        assert!(mcp_config_path().exists());
    }

    #[test]
    fn codex_fork_sandbox_on_exec() {
        let c = codex_fork_command("01a16ff1", std::path::Path::new("/t/out.txt"), "say hi");
        let a: Vec<String> = c
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            a,
            [
                "exec",
                "-s",
                "read-only",
                "fork",
                "01a16ff1",
                "--ephemeral",
                "--skip-git-repo-check",
                "-o",
                "/t/out.txt",
                "say hi"
            ]
        );
    }

    #[test]
    fn remote_tab_lifecycle() {
        const CHILD: &str = "ITERM_ORCHESTRATOR_TAB_TEST";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "agent::tests::remote_tab_lifecycle",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("ITERM_ORCHESTRATOR_HOME", dir.path())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let iterm = crate::iterm::FakeIterm {
                dir: dir.path().to_path_buf(),
            };
            let unrelated = iterm
                .open_tab("/tmp", "echo user", Some("user work"))
                .await
                .unwrap();
            let cfg = Config::default();
            ensure_remote_tab(&cfg, &iterm).await.unwrap();
            let first = iterm.list_sessions().await.unwrap();
            assert_eq!(first.len(), 2);
            ensure_remote_tab(&cfg, &iterm).await.unwrap();
            assert_eq!(iterm.list_sessions().await.unwrap(), first);
            let opts = RunOpts {
                label: "daily".into(),
                model: Some("schedule-model".into()),
                ..Default::default()
            };
            let live = start_remote_tab(&cfg, &iterm, "rundown task", &opts)
                .await
                .unwrap();
            let panes = iterm.list_sessions().await.unwrap();
            assert_eq!(panes.len(), 2);
            assert!(panes.iter().any(|s| s.id == unrelated));
            assert!(panes.iter().any(|s| Some(&s.id) == live.pane.as_ref()));
            assert!(!panes.iter().any(|s| s.id == first[1].id));
            let data = std::fs::read_to_string(dir.path().join("sessions.json")).unwrap();
            let fake: Vec<crate::iterm::FakeSession> = serde_json::from_str(&data).unwrap();
            let command = &fake
                .iter()
                .find(|s| Some(&s.id) == live.pane.as_ref())
                .unwrap()
                .command;
            assert!(command.contains("--remote-control"));
            assert!(command.contains("--model schedule-model"));
            assert!(command.contains("--strict-mcp-config"));
            assert!(command.contains(&crate::iterm::shell_quote(&claude_bin().to_string_lossy())));
            assert!(!command.contains("script -q"));
            assert!(std::process::Command::new("/bin/sh")
                .args(["-n", "-c", command])
                .status()
                .unwrap()
                .success());
            iterm
                .close_session(live.pane.as_ref().unwrap())
                .await
                .unwrap();
            ensure_remote_tab(&cfg, &iterm).await.unwrap();
            assert_eq!(iterm.list_sessions().await.unwrap().len(), 2);
            let mut headless = cfg.clone();
            headless.agent.mode = "headless".into();
            let current = iterm.list_sessions().await.unwrap();
            for pane in current.iter().filter(|s| s.id != unrelated) {
                iterm.close_session(&pane.id).await.unwrap();
            }
            ensure_remote_tab(&headless, &iterm).await.unwrap();
            assert_eq!(iterm.list_sessions().await.unwrap().len(), 1);
        });
    }

    #[test]
    fn reads_cost() {
        assert_eq!(
            total_cost(r#"[{"type":"result","total_cost_usd":0.42}]"#),
            Some(0.42)
        );
        assert_eq!(total_cost("x"), None);
    }

    #[test]
    fn reads_permission_denials() {
        let out = r#"[{"type":"system"},{"type":"result","result":"ok","permission_denials":[{"tool_name":"Edit","tool_input":{"file_path":"/repo/x.rs"}}]}]"#;
        let d = permission_denials(out);
        assert_eq!(d.len(), 1);
        assert!(d[0].starts_with("Edit ") && d[0].contains("/repo/x.rs"));
        assert!(permission_denials("plain text").is_empty());
    }
}
