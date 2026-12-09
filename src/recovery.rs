//! Machine-level recovery: Docker freeze detection and restart, iTerm2 restart with session
//! relaunch, and (opt-in) a full macOS restart that replays the relaunch plan on next boot.

use anyhow::{anyhow, Context, Result};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

use crate::iterm::{shell_quote, Iterm};
use crate::snapshot::{PaneHistory, Provider};
use crate::state::{RelaunchEntry, Store};

/// Append a line to `~/.iterm-orchestrator/restarts.jsonl`.
pub fn log_restart(target: &str, reason: &str, report: &[String]) {
    let line = serde_json::json!({ "at": chrono::Utc::now().to_rfc3339(), "target": target, "reason": reason, "report": report });
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(crate::config::Config::restarts_path())
    {
        use std::io::Write;
        let _ = writeln!(f, "{line}");
    }
}

pub async fn docker_ok(timeout_secs: u64) -> bool {
    crate::throttle::spawn_slot().await;
    let fut = Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match tokio::time::timeout(Duration::from_secs(timeout_secs), fut).await {
        Ok(Ok(st)) => st.success(),
        _ => false,
    }
}

async fn run(bin: &str, args: &[&str]) -> Result<()> {
    let st = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .status()
        .await
        .with_context(|| format!("spawn {bin}"))?;
    if st.success() {
        Ok(())
    } else {
        Err(anyhow!("{bin} {} exited {}", args.join(" "), st))
    }
}

/// Quit Docker Desktop (politely, then by force), relaunch it, and wait for the daemon.
pub async fn restart_docker(timeout_secs: u64) -> Result<()> {
    tracing::warn!("restarting Docker Desktop");
    let _ = run("osascript", &["-e", "tell application \"Docker\" to quit"]).await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let _ = run("pkill", &["-f", "Docker Desktop"]).await;
    let _ = run("pkill", &["-f", "com.docker.backend"]).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    run("open", &["-a", "Docker"]).await?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    while tokio::time::Instant::now() < deadline {
        if docker_ok(timeout_secs).await {
            tracing::info!("docker is back");
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
    Err(anyhow!("docker did not come back within 180s"))
}

pub fn relaunch_plan(panes: &[PaneHistory]) -> Vec<RelaunchEntry> {
    panes
        .iter()
        .filter(|p| p.provider.is_agent() || p.cwd.is_some())
        .map(|p| RelaunchEntry {
            pane_id: p.id.clone(),
            name: p.name.clone(),
            provider: p.provider.as_str().into(),
            cwd: p.cwd.clone(),
            agent_session_id: p.agent_session_id.clone(),
        })
        .collect()
}

/// The shell command that brings an agent session back in its directory.
pub fn relaunch_command(e: &RelaunchEntry) -> Option<String> {
    match Provider::parse(&e.provider) {
        Provider::Claude => Some(match &e.agent_session_id {
            Some(id) => format!("claude --resume {}", shell_quote(id)),
            None => "claude --continue".into(),
        }),
        Provider::Codex => Some(match &e.agent_session_id {
            Some(id) => format!("codex resume {}", shell_quote(id)),
            None => "codex resume --last".into(),
        }),
        Provider::Gemini => Some("gemini".into()),
        _ => None,
    }
}

pub async fn replay_relaunch_plan<I: Iterm>(iterm: &I, plan: &[RelaunchEntry]) -> Vec<String> {
    let mut report = Vec::new();
    for e in plan {
        let Some(cmd) = relaunch_command(e) else {
            continue;
        };
        let dir = e.cwd.clone().unwrap_or_else(|| {
            dirs::home_dir()
                .map(|h| h.to_string_lossy().into())
                .unwrap_or("/".into())
        });
        match iterm.open_tab(&dir, &cmd, Some(&e.name)).await {
            Ok(id) => report.push(format!(
                "relaunched {} as {} in {}",
                e.name,
                &id[..id.len().min(8)],
                dir
            )),
            Err(err) => report.push(format!("FAILED {}: {err:#}", e.name)),
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
    report
}

/// Save the plan, quit iTerm2, reopen it, and replay every agent session.
pub async fn restart_iterm<I: Iterm>(
    iterm: &I,
    store: &Store,
    panes: &[PaneHistory],
) -> Result<Vec<String>> {
    let plan = relaunch_plan(panes);
    store.save_relaunch_plan(&plan)?;
    let _ = run("osascript", &["-e", "tell application \"iTerm2\" to quit"]).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    if iterm.is_running().await {
        let _ = run("pkill", &["-x", "iTerm2"]).await;
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    run("open", &["-a", "iTerm"]).await?;
    tokio::time::sleep(Duration::from_secs(6)).await;
    let plan = store.take_relaunch_plan()?.unwrap_or_default();
    let report = replay_relaunch_plan(iterm, &plan).await;
    log_restart("iterm", "requested", &report);
    Ok(report)
}

/// Save the plan and restart macOS. The daemon (RunAtLoad) replays the plan on next login.
pub async fn restart_mac(store: &Store, panes: &[PaneHistory]) -> Result<()> {
    store.save_relaunch_plan(&relaunch_plan(panes))?;
    store.set_kv("pending_relaunch", "1")?;
    run(
        "osascript",
        &["-e", "tell application \"System Events\" to restart"],
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relaunch_commands() {
        let e = RelaunchEntry {
            pane_id: "a".into(),
            name: "n".into(),
            provider: "claude".into(),
            cwd: None,
            agent_session_id: Some("s 1".into()),
        };
        assert_eq!(relaunch_command(&e).unwrap(), "claude --resume 's 1'");
        let e2 = RelaunchEntry {
            provider: "shell".into(),
            ..e.clone()
        };
        assert!(relaunch_command(&e2).is_none());
        let e3 = RelaunchEntry {
            provider: "codex".into(),
            ..e.clone()
        };
        assert_eq!(relaunch_command(&e3).unwrap(), "codex resume 's 1'");
        let e4 = RelaunchEntry {
            provider: "codex".into(),
            agent_session_id: None,
            ..e
        };
        assert_eq!(relaunch_command(&e4).unwrap(), "codex resume --last");
    }
}
