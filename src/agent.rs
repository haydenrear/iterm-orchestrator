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
use crate::session::SessionRecord;

/// One headless agent run at a time, across schedules and actions.
static RUN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    v.push(
        crate::codex::codex_home()
            .join("sessions")
            .to_string_lossy()
            .into_owned(),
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

/// Flags shared by headless and Remote Control sessions: MCP, model, effort, permissions, dirs.
fn claude_session_flags(c: &mut Command, cfg: &Config, opts: &RunOpts, mcp: &std::path::Path) {
    c.arg("--mcp-config").arg(mcp).arg("--strict-mcp-config");
    if !cfg.agent.permission_mode.is_empty() {
        c.arg("--permission-mode").arg(&cfg.agent.permission_mode);
    }
    for d in opts.add_dirs.iter().cloned().chain(read_dirs()) {
        c.arg("--add-dir").arg(d);
    }
    c.arg("--allowedTools").arg(claude_allowed_tools(cfg));
    if !cfg.agent.effort.is_empty() {
        c.arg("--effort").arg(&cfg.agent.effort);
    }
    if let Some(m) = opts.model.as_ref().or(cfg.agent.model.as_ref()) {
        c.arg("--model").arg(m);
    }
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
/// (`task` set) start fresh with the task on stdin.
pub fn build_command(
    cfg: &Config,
    task: Option<&str>,
    fresh: bool,
    opts: &RunOpts,
) -> Result<(Command, Option<(PathBuf, String)>)> {
    let mcp = write_mcp_config()?;
    let home = home_dir();
    let provider = cfg.agent.provider.as_str();
    let mut save: Option<(PathBuf, String)> = None;
    let once = task.is_some();
    let mut cmd = match provider {
        "claude" => {
            let mut c = Command::new("claude");
            c.current_dir(&home);
            if once {
                c.arg("-p").arg("--output-format").arg("json");
                if cfg.agent.max_budget_usd_per_run > 0.0 {
                    c.arg("--max-budget-usd")
                        .arg(format!("{}", cfg.agent.max_budget_usd_per_run));
                }
                claude_session_flags(&mut c, cfg, opts, &mcp);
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
    Ok((cmd, save))
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// The interactive orchestrator agent in the foreground (persistent session).
pub async fn interactive(cfg: &Config, fresh: bool) -> Result<String> {
    let (mut cmd, save) = build_command(cfg, None, fresh, &RunOpts::default())?;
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
    let (mut cmd, _) = build_command(cfg, Some(task), true, opts)?;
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
    pub session_id: String,
    pub name: String,
    pub label: String,
    pub started: chrono::DateTime<chrono::Utc>,
    pub transcript: String,
}

fn live_path() -> PathBuf {
    Config::agent_dir().join("live.json")
}

pub fn live_session() -> Option<LiveSession> {
    let s: LiveSession = serde_json::from_str(&std::fs::read_to_string(live_path()).ok()?).ok()?;
    process_alive(s.pid).then_some(s)
}

fn process_alive(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Stop the live session (its whole process group). Returns the session it stopped.
pub async fn stop_live() -> Option<LiveSession> {
    let s = live_session()?;
    let group = format!("-{}", s.pid);
    let _ = Command::new("kill").args(["-TERM", &group]).status().await;
    for _ in 0..10 {
        if !process_alive(s.pid) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    if process_alive(s.pid) {
        let _ = Command::new("kill").args(["-KILL", &group]).status().await;
    }
    let _ = std::fs::remove_file(live_path());
    Some(s)
}

/// Stdins of the hidden terminals: `script` ends the session when its input closes, so the
/// daemon holds them open until the session is replaced.
static PTY_STDINS: std::sync::Mutex<Vec<tokio::process::ChildStdin>> =
    std::sync::Mutex::new(Vec::new());

/// Start a Remote Control session with `task` in a hidden terminal, after stopping the previous
/// one. Waits up to `timeout_secs` for the first turn to finish and returns its last message;
/// the session stays open to be continued from the Claude app.
pub async fn run_remote(
    cfg: &Config,
    task: &str,
    timeout_secs: u64,
    opts: &RunOpts,
) -> Result<String> {
    let _turn = RUN_LOCK.lock().await;
    if let Some(old) = stop_live().await {
        tracing::info!("stopped previous agent session {}", old.name);
    }
    if let Ok(mut v) = PTY_STDINS.lock() {
        v.clear();
    }
    let mcp = write_mcp_config()?;
    let home = home_dir();
    let runs = Config::agent_dir().join("runs");
    std::fs::create_dir_all(&runs)?;
    let stamp = chrono::Local::now();
    let task_file = runs.join(format!(
        "{}-{}.md",
        stamp.format("%Y%m%d-%H%M"),
        crate::project::safe_name(&opts.label)
    ));
    std::fs::write(&task_file, task)?;
    let session_id = uuid_v4();
    let name = format!(
        "iterm-orchestrator {} {}",
        opts.label,
        stamp.format("%a %H:%M")
    );
    let prompt = format!(
        "Your task for this run is in {}. Read it and do it now. This session is open in the Claude app as \"{name}\": say so in your notification so the user can continue here.",
        task_file.display()
    );
    let mut c = Command::new("script");
    c.args([
        "-q",
        "/dev/null",
        "claude",
        "--remote-control",
        &name,
        "--session-id",
        &session_id,
        "-n",
        &name,
    ]);
    claude_session_flags(&mut c, cfg, opts, &mcp);
    c.arg("--").arg(&prompt);
    clean_claude_env(&mut c);
    c.current_dir(&home)
        .env("TERM", "xterm-256color")
        .env("ITERM_ORCHESTRATOR_HOME", &home)
        .env("ITERM_ORCHESTRATOR_RUN", &opts.label)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = c
        .spawn()
        .context("start the Remote Control session (script + claude)")?;
    let pid = child
        .id()
        .ok_or_else(|| anyhow!("session exited at once"))?;
    if let (Some(stdin), Ok(mut v)) = (child.stdin.take(), PTY_STDINS.lock()) {
        v.push(stdin);
    }
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    let transcript = crate::project::claude_projects_dir()
        .join(crate::project::claude_slug(&home.to_string_lossy()))
        .join(format!("{session_id}.jsonl"));
    let live = LiveSession {
        pid,
        session_id: session_id.clone(),
        name: name.clone(),
        label: opts.label.clone(),
        started: chrono::Utc::now(),
        transcript: transcript.to_string_lossy().into_owned(),
    };
    std::fs::write(live_path(), serde_json::to_string_pretty(&live)?)?;

    // Started? Without a transcript after 90 s the session is waiting on a prompt (folder trust,
    // Remote Control sign-in) nobody can see.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
    while !transcript.exists() {
        if !process_alive(pid) {
            return Err(anyhow!("the agent session exited before starting (run `iterm-orchestrator attach` to see why)"));
        }
        if tokio::time::Instant::now() > deadline {
            return Err(anyhow!(
                "the agent session is waiting on a prompt (probably the one-time folder trust): run `iterm-orchestrator attach` once and accept it"
            ));
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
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
        if quiet && last.is_some() {
            return Ok(format!(
                "{} (session \"{name}\" stays open in the Claude app)",
                last.unwrap_or_default()
            ));
        }
        if !process_alive(pid) {
            return Ok(last.unwrap_or_else(|| "session ended".into()));
        }
        if tokio::time::Instant::now() > deadline {
            return Ok(format!(
                "still working after {timeout_secs}s; continue it in the Claude app as \"{name}\""
            ));
        }
    }
}

/// The command that takes the live (or a given) agent session over in a terminal.
pub fn attach_command(cfg: &Config, session_id: Option<&str>) -> Result<String> {
    let mcp = write_mcp_config()?;
    let mut parts = vec!["claude".to_string()];
    match session_id {
        Some(id) => parts.extend(["--resume".into(), id.into()]),
        None => {}
    }
    parts.extend(["--remote-control".into(), "iterm-orchestrator".into()]);
    parts.extend([
        "--mcp-config".into(),
        mcp.to_string_lossy().into_owned(),
        "--strict-mcp-config".into(),
    ]);
    if !cfg.agent.permission_mode.is_empty() {
        parts.extend([
            "--permission-mode".into(),
            cfg.agent.permission_mode.clone(),
        ]);
    }
    for d in read_dirs() {
        parts.extend(["--add-dir".into(), d]);
    }
    parts.extend(["--allowedTools".into(), claude_allowed_tools(cfg)]);
    if let Some(m) = &cfg.agent.model {
        parts.extend(["--model".into(), m.clone()]);
    }
    Ok(parts
        .iter()
        .map(|p| crate::iterm::shell_quote(p))
        .collect::<Vec<_>>()
        .join(" "))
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
                let mut c = Command::new("claude");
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

async fn query_codex(cwd: &str, id: &str, prompt: &str) -> Result<String> {
    let out_file = std::env::temp_dir().join(format!("iterm-orchestrator-codex-{}.txt", uuid_v4()));
    let mut c = Command::new("codex");
    c.args([
        "exec",
        "fork",
        id,
        "--ephemeral",
        "-s",
        "read-only",
        "--skip-git-repo-check",
        "-o",
    ])
    .arg(&out_file)
    .arg(prompt)
    .current_dir(cwd)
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
        let (once, save) = build_command(&cfg, Some("hello"), true, &opts).unwrap();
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
        assert!(a.windows(2).any(|w| w == ["--add-dir", "/r/app"]));
        assert!(!a.contains(&"hello".to_string()), "the task goes on stdin");
        assert!(!a.contains(&"--session-id".to_string()) && save.is_none());
        let (inter, save) = build_command(&cfg, None, true, &RunOpts::default()).unwrap();
        assert!(args(&inter).contains(&"--session-id".to_string()));
        assert!(save.is_some());
        assert!(mcp_config_path().exists());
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
