//! iTerm2 adapter. First pass drives iTerm2 through its AppleScript dictionary via `osascript`,
//! which needs no protobuf/websocket client and works out of the box. The `Iterm` trait keeps
//! the door open for a native Python-API (websocket) adapter later.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use tokio::process::Command;

/// One iTerm2 session (a pane). `id` is the UUID iTerm2 also exports as `ITERM_SESSION_ID`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub window: i64,
    pub tab: i64,
    pub name: String,
    pub tty: String,
    pub processing: bool,
    pub at_prompt: bool,
}

use std::future::Future;

/// Every method returns a `Send` future so the adapter can be used from axum handlers and
/// spawned tasks.
pub trait Iterm: Send + Sync {
    fn list_sessions(&self) -> impl Future<Output = Result<Vec<Session>>> + Send;
    fn contents(&self, id: &str) -> impl Future<Output = Result<String>> + Send;
    fn write_text(
        &self,
        id: &str,
        text: &str,
        newline: bool,
    ) -> impl Future<Output = Result<()>> + Send;
    fn close_session(&self, id: &str) -> impl Future<Output = Result<()>> + Send;
    #[allow(dead_code)]
    fn select_session(&self, id: &str) -> impl Future<Output = Result<()>> + Send;
    /// Open a new tab running `command` (after `cd dir`), returns the new session id.
    fn open_tab(
        &self,
        dir: &str,
        command: &str,
        name: Option<&str>,
    ) -> impl Future<Output = Result<String>> + Send;
    fn is_running(&self) -> impl Future<Output = bool> + Send;
}

#[derive(Debug, Clone, Default)]
pub struct AppleScriptIterm;

const FIELD_SEP: &str = "\u{1f}";
const ROW_SEP: &str = "\u{1e}";

async fn osascript(script: &str) -> Result<String> {
    let out = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .await
        .context("spawn osascript")?;
    if !out.status.success() {
        return Err(anyhow!(
            "osascript failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    while s.ends_with('\n') {
        s.pop();
    }
    Ok(s)
}

fn quote(s: &str) -> String {
    let mut q = String::with_capacity(s.len() + 2);
    q.push('"');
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

fn find_session_prelude(id: &str) -> String {
    format!(
        r#"tell application "iTerm2"
set target to missing value
repeat with w in windows
  repeat with t in tabs of w
    repeat with s in sessions of t
      if unique id of s is {id} then
        set target to s
      end if
    end repeat
  end repeat
end repeat
if target is missing value then error "session not found"
"#,
        id = quote(id)
    )
}

pub fn parse_session_listing(raw: &str) -> Vec<Session> {
    raw.split(ROW_SEP)
        .filter(|r| !r.trim().is_empty())
        .filter_map(|row| {
            let f: Vec<&str> = row.split(FIELD_SEP).collect();
            if f.len() < 7 {
                return None;
            }
            Some(Session {
                window: f[0].trim().parse().unwrap_or(0),
                tab: f[1].trim().parse().unwrap_or(0),
                id: f[2].trim().to_string(),
                name: f[3].trim().to_string(),
                tty: f[4].trim().to_string(),
                processing: f[5].trim() == "true",
                at_prompt: f[6].trim() == "true",
            })
        })
        .collect()
}

impl Iterm for AppleScriptIterm {
    async fn list_sessions(&self) -> Result<Vec<Session>> {
        let script = format!(
            r#"tell application "iTerm2"
set fs to ASCII character 31
set rs to ASCII character 30
set out to ""
set wi to 0
repeat with w in windows
  set wi to wi + 1
  set ti to 0
  repeat with t in tabs of w
    set ti to ti + 1
    repeat with s in sessions of t
      set out to out & wi & fs & ti & fs & (unique id of s) & fs & (name of s) & fs & (tty of s) & fs & (is processing of s) & fs & (is at shell prompt of s) & rs
    end repeat
  end repeat
end repeat
return out
end tell"#
        );
        let raw = osascript(&script).await?;
        Ok(parse_session_listing(&raw))
    }

    async fn contents(&self, id: &str) -> Result<String> {
        let script = format!(
            "{}return contents of target\nend tell",
            find_session_prelude(id)
        );
        osascript(&script).await
    }

    async fn write_text(&self, id: &str, text: &str, newline: bool) -> Result<()> {
        let nl = if newline { "" } else { " newline NO" };
        let script = format!(
            "{}tell target to write text {}{}\nend tell",
            find_session_prelude(id),
            quote(text),
            nl
        );
        osascript(&script).await.map(|_| ())
    }

    async fn close_session(&self, id: &str) -> Result<()> {
        let script = format!("{}close target\nend tell", find_session_prelude(id));
        osascript(&script).await.map(|_| ())
    }

    async fn select_session(&self, id: &str) -> Result<()> {
        let script = format!("{}select target\nend tell", find_session_prelude(id));
        osascript(&script).await.map(|_| ())
    }

    async fn open_tab(&self, dir: &str, command: &str, name: Option<&str>) -> Result<String> {
        let cd = format!("cd {} && {}", shell_quote(dir), command);
        let rename = name
            .map(|n| format!("set name of s to {}\n", quote(n)))
            .unwrap_or_default();
        let script = format!(
            r#"tell application "iTerm2"
if (count of windows) is 0 then
  create window with default profile
end if
tell current window
  set t to (create tab with default profile)
  set s to current session of t
  {rename}tell s to write text {cmd}
  return unique id of s
end tell
end tell"#,
            rename = rename,
            cmd = quote(&cd)
        );
        osascript(&script).await
    }

    async fn is_running(&self) -> bool {
        let out = Command::new("pgrep")
            .args(["-x", "iTerm2"])
            .stdin(Stdio::null())
            .output()
            .await;
        matches!(out, Ok(o) if o.status.success())
    }
}

pub fn shell_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "-_./:=+@%".contains(c))
    {
        return s.to_string();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Best-effort: the foreground process of a tty and its working directory.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TtyInfo {
    pub pid: Option<u32>,
    pub command: String,
    pub cwd: Option<String>,
}

pub async fn inspect_tty(tty: &str) -> TtyInfo {
    let short = tty.trim_start_matches("/dev/");
    let ps = Command::new("ps")
        .args(["-t", short, "-o", "pid=,stat=,command="])
        .stdin(Stdio::null())
        .output()
        .await;
    let Ok(ps) = ps else {
        return TtyInfo::default();
    };
    let text = String::from_utf8_lossy(&ps.stdout);
    // Prefer the foreground process group member (stat contains '+'), else the last process.
    let mut chosen: Option<(u32, String)> = None;
    for line in text.lines() {
        let mut parts = line.trim().splitn(3, char::is_whitespace);
        let pid = parts.next().and_then(|p| p.parse::<u32>().ok());
        let stat = parts.next().unwrap_or("");
        let cmd = parts.next().unwrap_or("").trim().to_string();
        if let Some(pid) = pid {
            if stat.contains('+') || chosen.is_none() {
                chosen = Some((pid, cmd));
            }
        }
    }
    let Some((pid, command)) = chosen else {
        return TtyInfo::default();
    };
    let cwd = Command::new("lsof")
        .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.starts_with('n'))
                .map(|l| l[1..].to_string())
        });
    TtyInfo {
        pid: Some(pid),
        command,
        cwd,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_listing() {
        let raw = format!(
            "1{f}2{f}ABC{f}my (claude){f}/dev/ttys001{f}true{f}false{r}1{f}3{f}DEF{f}shell{f}/dev/ttys002{f}false{f}true{r}",
            f = FIELD_SEP,
            r = ROW_SEP
        );
        let s = parse_session_listing(&raw);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].id, "ABC");
        assert!(s[0].processing && !s[0].at_prompt);
        assert_eq!(s[1].tab, 3);
        assert!(s[1].at_prompt);
    }

    #[test]
    fn quotes_applescript() {
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("/Users/x/repo"), "/Users/x/repo");
    }
}
