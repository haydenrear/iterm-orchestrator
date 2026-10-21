//! The thinking part. Drives an agent CLI headless (default: `claude -p`) so the user's existing
//! login is reused and no API key has to live in this daemon. Any CLI that reads a prompt on
//! stdin, or takes `{prompt}` as an argument, can be configured instead (codex exec, gemini -p).

use anyhow::{anyhow, Context, Result};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::config::BrainConfig;
use crate::snapshot::{tail_lines, PaneHistory};

#[derive(Clone)]
pub struct Brain {
    cfg: BrainConfig,
    system: String,
}

impl Brain {
    pub fn new(cfg: BrainConfig, system: String) -> Self {
        Self { cfg, system }
    }

    pub async fn think(&self, prompt: &str) -> Result<String> {
        let full = format!("{}\n\n{}", self.system, prompt);
        let (bin, args) = self
            .cfg
            .command
            .split_first()
            .ok_or_else(|| anyhow!("brain.command is empty"))?;
        let inline = args.iter().any(|a| a.contains("{prompt}"));
        let args: Vec<String> = args.iter().map(|a| a.replace("{prompt}", &full)).collect();
        let mut cmd = Command::new(bin);
        cmd.args(&args)
            .stdin(if inline {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("CLAUDECODE")
            .env_remove("CLAUDE_CODE_ENTRYPOINT");
        let mut child = cmd.spawn().with_context(|| format!("spawn {bin}"))?;
        if !inline {
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(full.as_bytes()).await?;
                drop(stdin);
            }
        }
        let out = tokio::time::timeout(
            Duration::from_secs(self.cfg.timeout_secs),
            child.wait_with_output(),
        )
        .await
        .map_err(|_| anyhow!("brain timed out after {}s", self.cfg.timeout_secs))??;
        if !out.status.success() {
            return Err(anyhow!(
                "{bin} exited {}: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(extract_text(&String::from_utf8_lossy(&out.stdout)))
    }
}

/// `claude -p --output-format json` prints either `{"type":"result","result":...}` or an array
/// of messages ending in that result object (newer CLIs); plain CLIs print text.
pub fn extract_text(stdout: &str) -> String {
    let trimmed = stdout.trim();
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let candidates: Vec<&serde_json::Value> = match &v {
            serde_json::Value::Array(items) => items.iter().rev().collect(),
            other => vec![other],
        };
        for c in candidates {
            if let Some(s) = c.get("result").and_then(|x| x.as_str()) {
                return s.trim().to_string();
            }
        }
        for key in ["text", "response", "output"] {
            if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
                return s.trim().to_string();
            }
        }
    }
    trimmed.to_string()
}

/// Everything the brain needs to know about the terminals, as text.
pub fn context_pack(panes: &[PaneHistory], screen_lines: usize, findings: &[String]) -> String {
    let mut s = String::new();
    s.push_str(&format!("# Terminal snapshot ({} panes)\n\n", panes.len()));
    for p in panes {
        s.push_str(&format!(
            "## Pane {} — {}\nprovider: {}\nstate: {}\ncwd: {}\nwindow/tab: {}/{}\nlast change: {}\n",
            &p.id[..p.id.len().min(8)],
            p.name,
            p.provider.as_str(),
            p.state.as_str(),
            p.cwd.as_deref().unwrap_or("?"),
            p.window,
            p.tab,
            p.last_change.to_rfc3339()
        ));
        if let Some(m) = &p.last_assistant_message {
            s.push_str("last agent message:\n```\n");
            s.push_str(&tail_lines(m, 30));
            s.push_str("\n```\n");
        }
        s.push_str("recent screen:\n```\n");
        s.push_str(&tail_lines(&p.screen, screen_lines));
        s.push_str("\n```\n\n");
    }
    if !findings.is_empty() {
        s.push_str("# Open findings\n");
        for f in findings {
            s.push_str(&format!("- {f}\n"));
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_claude_json_or_plain() {
        assert_eq!(extract_text(r#"{"result":"  hi ","type":"result"}"#), "hi");
        assert_eq!(
            extract_text(
                r#"[{"type":"system","subtype":"init"},{"type":"assistant"},{"type":"result","result":"PONG"}]"#
            ),
            "PONG"
        );
        assert_eq!(extract_text("plain\n"), "plain");
        assert_eq!(extract_text("{\"other\":1}"), "{\"other\":1}");
    }
}
