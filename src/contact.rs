//! Reaching the user: macOS notification, iMessage, Mail, or an external contact command
//! (the "contact plugin"). Channels are tried in configured order; the first success wins.

use anyhow::{anyhow, Context, Result};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::config::ContactConfig;
use crate::state::Store;

#[derive(Clone)]
pub struct Contact {
    cfg: ContactConfig,
    store: Store,
}

impl Contact {
    pub fn new(cfg: ContactConfig, store: Store) -> Self {
        Self { cfg, store }
    }

    /// Send through the first working channel. `key` de-duplicates: the same key is not
    /// re-sent within the cooldown window. Returns the channel that delivered.
    pub async fn notify(&self, key: &str, subject: &str, body: &str) -> Result<Option<String>> {
        if !self
            .store
            .contact_allowed(key, self.cfg.cooldown_secs as i64)?
        {
            tracing::debug!(key, "contact suppressed by cooldown");
            return Ok(None);
        }
        self.send_now(subject, body).await.map(Some)
    }

    pub async fn send_now(&self, subject: &str, body: &str) -> Result<String> {
        let mut errors = Vec::new();
        for ch in &self.cfg.channels {
            let r = match ch.as_str() {
                "notification" => notification(subject, body).await,
                "imessage" => imessage(&self.cfg.imessage_to, subject, body).await,
                "mail" => mail(&self.cfg.mail_to, subject, body).await,
                "command" => command(&self.cfg.command, subject, body).await,
                other => Err(anyhow!("unknown contact channel {other}")),
            };
            match r {
                Ok(()) => {
                    let _ = self
                        .store
                        .event("contact", None, &format!("{ch}: {subject}"));
                    return Ok(ch.clone());
                }
                Err(e) => errors.push(format!("{ch}: {e:#}")),
            }
        }
        Err(anyhow!(
            "no contact channel delivered: {}",
            errors.join("; ")
        ))
    }
}

fn applescript_str(s: &str) -> String {
    let mut q = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            '\n' => q.push_str("\" & linefeed & \""),
            '\r' => {}
            _ => q.push(ch),
        }
    }
    q.push('"');
    q
}

async fn osascript(script: &str) -> Result<()> {
    let out = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .await
        .context("spawn osascript")?;
    if out.status.success() {
        Ok(())
    } else {
        Err(anyhow!("{}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

pub async fn notification(subject: &str, body: &str) -> Result<()> {
    let body_short: String = body.chars().take(240).collect();
    osascript(&format!(
        "display notification {} with title {} subtitle \"iTerm orchestrator\"",
        applescript_str(&body_short),
        applescript_str(subject)
    ))
    .await
}

pub async fn imessage(to: &str, subject: &str, body: &str) -> Result<()> {
    if to.is_empty() {
        return Err(anyhow!("contact.imessage_to is empty"));
    }
    let text = format!("{subject}\n{body}");
    osascript(&format!(
        r#"tell application "Messages"
set svc to 1st account whose service type = iMessage
set who to participant {} of svc
send {} to who
end tell"#,
        applescript_str(to),
        applescript_str(&text)
    ))
    .await
}

pub async fn mail(to: &str, subject: &str, body: &str) -> Result<()> {
    if to.is_empty() {
        return Err(anyhow!("contact.mail_to is empty"));
    }
    osascript(&format!(
        r#"tell application "Mail"
set m to make new outgoing message with properties {{subject:{}, content:{}, visible:false}}
tell m to make new to recipient at end of to recipients with properties {{address:{}}}
send m
end tell"#,
        applescript_str(subject),
        applescript_str(body),
        applescript_str(to)
    ))
    .await
}

pub async fn command(cmd: &[String], subject: &str, body: &str) -> Result<()> {
    let Some((bin, args)) = cmd.split_first() else {
        return Err(anyhow!("contact.command is empty"));
    };
    let mut child = Command::new(bin)
        .args(args)
        .arg(subject)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {bin}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(body.as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if out.status.success() {
        Ok(())
    } else {
        Err(anyhow!(
            "{bin} exited {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}
