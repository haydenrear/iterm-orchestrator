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
            c.current_dir(&home)
                .arg("--mcp-config")
                .arg(&mcp)
                .arg("--strict-mcp-config");
            if let Some(m) = &cfg.agent.model {
                c.arg("--model").arg(m);
            }
            if once {
                c.arg("-p")
                    .arg("--output-format")
                    .arg("json")
                    .arg("--permission-mode")
                    .arg("acceptEdits")
                    .arg("--allowedTools")
                    .arg("mcp__iterm-orchestrator");
                for t in &cfg.agent.allowed_tools {
                    c.arg(t);
                }
                for d in &opts.add_dirs {
                    c.arg("--add-dir").arg(d);
                }
            } else if cfg.agent.persistent_session {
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
            if let Some(m) = &cfg.agent.model {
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
    cmd.env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .env("ITERM_ORCHESTRATOR_HOME", &home)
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
    Ok(crate::brain::extract_text(&String::from_utf8_lossy(
        &out.stdout,
    )))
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
        if s.provider != "claude" {
            return Err(anyhow!(
                "query_session supports Claude Code sessions; {} is {} (nudge its pane instead)",
                s.id,
                s.provider
            ));
        }
        if s.id.starts_with("pane:") {
            return Err(anyhow!("session {} has no agent session id yet", s.id));
        }
        let mut c = Command::new("claude");
        c.args([
            "-p",
            "--resume",
            &s.id,
            "--fork-session",
            "--output-format",
            "json",
            "--tools",
            "",
        ]);
        c
    };
    cmd.current_dir(&cwd)
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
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
        };
        let (once, save) = build_command(&cfg, Some("hello"), true, &opts).unwrap();
        let a = args(&once);
        assert!(a.contains(&"--mcp-config".to_string()) && a.contains(&"-p".to_string()));
        assert!(a.contains(&"acceptEdits".to_string()) && a.contains(&"Edit".to_string()));
        assert!(a.windows(2).any(|w| w == ["--add-dir", "/r/app"]));
        assert!(!a.contains(&"hello".to_string()), "the task goes on stdin");
        assert!(!a.contains(&"--session-id".to_string()) && save.is_none());
        let (inter, save) = build_command(&cfg, None, true, &RunOpts::default()).unwrap();
        assert!(args(&inter).contains(&"--session-id".to_string()));
        assert!(save.is_some());
        assert!(mcp_config_path().exists());
    }
}
