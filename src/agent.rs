//! The orchestrator agent: a Claude Code (or Codex) session run from `~/.iterm-orchestrator` with the iterm-orchestrator MCP
//! tools. Interactive (`iterm-orchestrator agent`) or one-shot (`iterm-orchestrator agent --once --task ...`), the latter also
//! spawned by the daemon on a schedule and by `mode = "agent"` actions.

use anyhow::{anyhow, Context, Result};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use tokio::process::Command;

use crate::config::{home_dir, Config};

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

/// Build the provider command. `once` runs headless with `task`; otherwise interactive.
pub fn build_command(
    cfg: &Config,
    task: Option<&str>,
    once: bool,
    fresh: bool,
) -> Result<(Command, Option<(PathBuf, String)>)> {
    let mcp = write_mcp_config()?;
    let home = home_dir();
    let provider = cfg.agent.provider.as_str();
    let mut save: Option<(PathBuf, String)> = None;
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
            if cfg.agent.persistent_session {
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
            if once {
                c.arg("-p")
                    .arg("--output-format")
                    .arg("json")
                    .arg("--allowedTools")
                    .arg("mcp__iterm-orchestrator")
                    .arg("Read");
                c.arg("--").arg(task.unwrap_or("Scheduled review."));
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
                c.arg(task.unwrap_or("Scheduled review."));
            }
            c
        }
        other => {
            return Err(anyhow!(
                "agent.provider must be claude or codex, got {other}"
            ))
        }
    };
    cmd.env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .env("ITERM_ORCHESTRATOR_HOME", &home);
    Ok((cmd, save))
}

fn json_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Run the agent in the foreground (interactive) or headless, returning its final text.
pub async fn run(cfg: &Config, task: Option<String>, once: bool, fresh: bool) -> Result<String> {
    let (mut cmd, save) = build_command(cfg, task.as_deref(), once, fresh)?;
    if let Some((path, id)) = &save {
        std::fs::write(path, id)?;
    }
    if !once {
        let status = cmd
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .await
            .context("launch agent")?;
        return Ok(format!("agent exited {status}"));
    }
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(cfg.agent.timeout_secs),
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await
    .map_err(|_| anyhow!("agent timed out after {}s", cfg.agent.timeout_secs))?
    .context("launch agent")?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        // A stale persisted session id is the common failure: retry once with a fresh one.
        if !fresh
            && cfg.agent.persistent_session
            && (stderr.contains("No conversation found") || stderr.contains("session"))
        {
            tracing::warn!(
                "agent session resume failed, starting fresh: {}",
                stderr.trim()
            );
            return Box::pin(run(cfg, task, once, true)).await;
        }
        return Err(anyhow!("agent exited {}: {}", out.status, stderr.trim()));
    }
    Ok(crate::brain::extract_text(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

/// Fire-and-forget one-shot run from inside the daemon (actions with `mode = "agent"`).
pub fn spawn_once(cfg: Arc<Config>, task: String) {
    tokio::spawn(async move {
        match run(&cfg, Some(task.clone()), true, false).await {
            Ok(answer) => {
                tracing::info!(
                    "agent: {}",
                    answer.lines().take(3).collect::<Vec<_>>().join(" / ")
                );
                if let Ok(store) = crate::state::Store::open(&Config::db_path()) {
                    let _ = store.event(
                        "agent_run",
                        None,
                        &format!(
                            "{}\n---\n{}",
                            task.chars().take(200).collect::<String>(),
                            answer
                        ),
                    );
                }
            }
            Err(e) => tracing::warn!("agent run failed: {e:#}"),
        }
    });
}

/// The daemon's scheduler: every `agent.every_mins`, run the scheduled review prompt.
pub async fn schedule_loop(cfg: Arc<Config>) {
    let mins = cfg.agent.every_mins;
    if mins == 0 {
        return;
    }
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(mins * 60));
    tick.tick().await;
    loop {
        tick.tick().await;
        let prompts = Config::load_prompts().unwrap_or_default();
        let task = prompts
            .get("scheduled_review")
            .unwrap_or("Scheduled review.")
            .to_string();
        match run(&cfg, Some(task), true, false).await {
            Ok(a) => {
                tracing::info!(
                    "scheduled review: {}",
                    a.lines().take(2).collect::<Vec<_>>().join(" / ")
                );
                if let Ok(store) = crate::state::Store::open(&Config::db_path()) {
                    let _ = store.event("scheduled_review", None, &a);
                }
            }
            Err(e) => tracing::warn!("scheduled review failed: {e:#}"),
        }
    }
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
    fn claude_once_command_has_mcp_and_task() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("ITERM_ORCHESTRATOR_HOME", dir.path());
        let cfg = Config::default();
        let (cmd, save) = build_command(&cfg, Some("hello"), true, true).unwrap();
        let args: Vec<String> = cmd
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.iter().any(|a| a == "--mcp-config"));
        assert!(args.iter().any(|a| a == "--session-id"));
        assert_eq!(args.last().unwrap(), "hello");
        assert!(save.is_some());
        assert!(mcp_config_path().exists());
    }
}
