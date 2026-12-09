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
    /// Foreground process and cwd of a session.
    fn inspect(&self, s: &Session) -> impl Future<Output = TtyInfo> + Send;
    /// Every session with its screen, in one round trip (issue #39: one `osascript` per poll,
    /// not one per pane).
    fn snapshot(&self) -> impl Future<Output = Result<Vec<(Session, String)>>> + Send;
    /// Foreground process and cwd of every session, keyed by session id, in one pass (one `ps`
    /// and one `lsof` for all panes).
    fn inspect_all(
        &self,
        sessions: &[Session],
    ) -> impl Future<Output = std::collections::HashMap<String, TtyInfo>> + Send;
}

/// Enter as a TUI reads it: a lone carriage return. `write_text(.., true)` sends it as a
/// separate write after the text.
pub const ENTER: &str = "\r";

/// Pause between typing text and pressing Enter.
const SUBMIT_SETTLE: std::time::Duration = std::time::Duration::from_millis(300);

/// Shortest text (ignoring whitespace) `still_on_input_line` will judge: a short answer such
/// as `1` or `yes` also matches hint and status lines by chance.
const MIN_JUDGED_CHARS: usize = 8;

/// Whether `text`, already followed by Enter, still sits in an agent's composer: the last prompt
/// line on screen (Codex `›`, Claude Code `>` / `❯`) and the lines continuing it, up to a blank
/// line or a box border, hold the start or end of the text, or a collapsed paste. Whitespace and
/// box borders are ignored so wrapping doesn't matter. `None` when it can't tell: no prompt line
/// on screen, or a text too short to recognise.
pub fn still_on_input_line(screen: &str, text: &str) -> Option<bool> {
    let want: Vec<char> = squash(text).chars().collect();
    if want.len() < MIN_JUDGED_CHARS {
        return None;
    }
    let composer = composer(screen)?;
    let n = want.len().min(24);
    let head: String = want[..n].iter().collect();
    let tail: String = want[want.len() - n..].iter().collect();
    Some(composer.contains(&head) || composer.contains(&tail) || composer.contains("[Pasted"))
}

/// Whether the composer holds `text` and nothing else (or only a collapsed paste), so pressing
/// Enter again can't send anything the user typed.
pub fn composer_holds_only(screen: &str, text: &str) -> bool {
    let Some(c) = composer(screen) else {
        return false;
    };
    let body: String = c.chars().skip(1).collect();
    body == squash(text) || (body.starts_with("[Pasted") && body.ends_with(']'))
}

const BORDERS: &str = "│╭╮╰╯─━|";

fn squash(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !BORDERS.contains(*c))
        .collect()
}

/// The squashed composer, starting with its prompt glyph: the last prompt line on screen and the
/// lines continuing it, up to a blank line or a box border.
fn composer(screen: &str) -> Option<String> {
    let lines: Vec<&str> = screen.lines().collect();
    let start = lines.iter().rposition(|l| {
        let l = l.trim_start_matches(|c: char| c.is_whitespace() || c == '│' || c == '|');
        l.starts_with('›') || l.starts_with('>') || l.starts_with('❯')
    })?;
    let ends_composer = |l: &&str| {
        let t = l.trim();
        t.is_empty() || t.starts_with('╰') || t.chars().all(|c| BORDERS.contains(c))
    };
    let end = lines[start + 1..]
        .iter()
        .position(ends_composer)
        .map_or(lines.len(), |i| start + 1 + i);
    Some(squash(&lines[start..end].join("\n")))
}

#[derive(Debug, Clone, Default)]
pub struct AppleScriptIterm;

const FIELD_SEP: &str = "\u{1f}";
const ROW_SEP: &str = "\u{1e}";

async fn osascript(script: &str) -> Result<String> {
    crate::throttle::spawn_slot().await;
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

/// `parse_session_listing` rows with an eighth field, the screen. The screen is the rest of the
/// row, so a stray field separator in it stays part of the screen.
pub fn parse_snapshot(raw: &str) -> Vec<(Session, String)> {
    raw.split(ROW_SEP)
        .filter(|r| !r.trim().is_empty())
        .filter_map(|row| {
            let f: Vec<&str> = row.splitn(8, FIELD_SEP).collect();
            if f.len() < 8 {
                return None;
            }
            let head = f[..7].join(FIELD_SEP);
            let session = parse_session_listing(&head).into_iter().next()?;
            Some((session, f[7].to_string()))
        })
        .collect()
}

/// One `write text` of an AppleScript string expression, with no newline of its own.
async fn write_keys(id: &str, literal: &str) -> Result<()> {
    let script = format!(
        "{}tell target to write text {} newline NO\nend tell",
        find_session_prelude(id),
        literal
    );
    osascript(&script).await.map(|_| ())
}

impl Iterm for AppleScriptIterm {
    async fn inspect(&self, s: &Session) -> TtyInfo {
        inspect_tty(&s.tty).await
    }

    async fn list_sessions(&self) -> Result<Vec<Session>> {
        let script = r#"tell application "iTerm2"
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
end tell"#.to_string();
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

    async fn snapshot(&self) -> Result<Vec<(Session, String)>> {
        let script = r#"tell application "iTerm2"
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
      try
        set sc to ""
        try
          set sc to (contents of s)
        end try
        set out to out & wi & fs & ti & fs & (unique id of s) & fs & (name of s) & fs & (tty of s) & fs & (is processing of s) & fs & (is at shell prompt of s) & fs & sc & rs
      end try
    end repeat
  end repeat
end repeat
return out
end tell"#;
        let raw = osascript(script).await?;
        Ok(parse_snapshot(&raw))
    }

    async fn inspect_all(
        &self,
        sessions: &[Session],
    ) -> std::collections::HashMap<String, TtyInfo> {
        let ttys: Vec<String> = sessions.iter().map(|s| s.tty.clone()).collect();
        let by_tty = inspect_ttys(&ttys).await;
        sessions
            .iter()
            .filter_map(|s| {
                let info = by_tty.get(s.tty.trim_start_matches("/dev/"))?;
                Some((s.id.clone(), info.clone()))
            })
            .collect()
    }

    async fn write_text(&self, id: &str, text: &str, newline: bool) -> Result<()> {
        // `quote` drops CR, so a lone Enter is spelled as its character code.
        const CR: &str = "(ASCII character 13)";
        let literal = if text == ENTER {
            CR.into()
        } else {
            quote(text)
        };
        write_keys(id, &literal).await?;
        if newline {
            // Text and newline in one burst reads as a paste in Codex: the newline lands in the
            // input box instead of submitting it. Press Enter as its own, later keystroke.
            tokio::time::sleep(SUBMIT_SETTLE).await;
            write_keys(id, CR).await?;
        }
        Ok(())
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
        let cd = typed_launch(&format!("cd {} && {}", shell_quote(dir), command))?;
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
        crate::throttle::spawn_slot().await;
        let out = Command::new("pgrep")
            .args(["-x", "iTerm2"])
            .stdin(Stdio::null())
            .output()
            .await;
        matches!(out, Ok(o) if o.status.success())
    }
}

/// A new tab's text arrives before zsh's line editor owns the tty, so the kernel's canonical
/// line buffer (MAX_CANON, 1024 bytes on macOS) silently truncates a longer line mid-quote.
const MAX_TYPED_LINE: usize = 900;

/// The line to type into a fresh tab: `line` itself when it fits, otherwise a short command
/// running it from a self-deleting launcher script.
fn typed_launch(line: &str) -> Result<String> {
    if line.len() <= MAX_TYPED_LINE {
        return Ok(line.to_string());
    }
    let dir = crate::config::home_dir().join("agent").join("launch");
    std::fs::create_dir_all(&dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let path = dir.join(format!("{nanos}-{}.sh", std::process::id()));
    std::fs::write(&path, launcher_script(line))
        .with_context(|| format!("write {}", path.display()))?;
    Ok(format!("/bin/sh {}", shell_quote(&path.to_string_lossy())))
}

fn launcher_script(line: &str) -> String {
    format!("#!/bin/sh\nrm -f \"$0\"\n{line}\n")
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
    /// When the foreground process started (ties a Codex tab to the thread it created).
    pub started: Option<chrono::DateTime<chrono::Utc>>,
}

/// `ps -o etime` (`[[dd-]hh:]mm:ss`) as seconds.
pub fn parse_etime(s: &str) -> Option<i64> {
    let s = s.trim();
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<i64>().ok()?, r),
        None => (0, s),
    };
    let parts: Vec<i64> = rest
        .split(':')
        .map(|x| x.parse().ok())
        .collect::<Option<_>>()?;
    let secs = match parts.as_slice() {
        [h, m, s] => h * 3600 + m * 60 + s,
        [m, s] => m * 60 + s,
        _ => return None,
    };
    Some(days * 86400 + secs)
}

pub async fn inspect_tty(tty: &str) -> TtyInfo {
    let short = tty.trim_start_matches("/dev/").to_string();
    inspect_ttys(std::slice::from_ref(&short))
        .await
        .remove(&short)
        .unwrap_or_default()
}

/// The foreground process of each tty in `want` (bare names, `ttys001`), from one
/// `ps -axo pid=,tty=,stat=,etime=,command=` listing: the last process whose stat holds `+`
/// (foreground process group), else the first process on the tty.
pub fn choose_foreground(
    ps: &str,
    want: &std::collections::HashSet<String>,
) -> std::collections::HashMap<String, (u32, String, Option<i64>)> {
    let mut chosen: std::collections::HashMap<String, (u32, String, Option<i64>)> =
        Default::default();
    for line in ps.lines() {
        let mut parts = line.split_whitespace();
        let Some(pid) = parts.next().and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        let tty = parts.next().unwrap_or("").trim_start_matches("/dev/");
        if !want.contains(tty) {
            continue;
        }
        let stat = parts.next().unwrap_or("");
        let etime = parts.next().and_then(parse_etime);
        let cmd = parts.collect::<Vec<_>>().join(" ");
        if stat.contains('+') || !chosen.contains_key(tty) {
            chosen.insert(tty.to_string(), (pid, cmd, etime));
        }
    }
    chosen
}

/// `lsof -Fpn` output (`p<pid>` then `n<path>` lines) as pid -> cwd.
pub fn parse_lsof_cwds(out: &str) -> std::collections::HashMap<u32, String> {
    let mut map = std::collections::HashMap::new();
    let mut pid: Option<u32> = None;
    for l in out.lines() {
        if let Some(p) = l.strip_prefix('p') {
            pid = p.trim().parse().ok();
        } else if let (Some(n), Some(p)) = (l.strip_prefix('n'), pid) {
            map.entry(p).or_insert_with(|| n.to_string());
        }
    }
    map
}

/// Foreground process and cwd of many ttys at once: one `ps` and one `lsof` whatever the number
/// of panes (issue #39). Keyed by bare tty name.
pub async fn inspect_ttys(ttys: &[String]) -> std::collections::HashMap<String, TtyInfo> {
    let want: std::collections::HashSet<String> = ttys
        .iter()
        .map(|t| t.trim_start_matches("/dev/").to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if want.is_empty() {
        return Default::default();
    }
    crate::throttle::spawn_slot().await;
    let Ok(ps) = Command::new("ps")
        .args(["-axo", "pid=,tty=,stat=,etime=,command="])
        .stdin(Stdio::null())
        .output()
        .await
    else {
        return Default::default();
    };
    let chosen = choose_foreground(&String::from_utf8_lossy(&ps.stdout), &want);
    let pids: Vec<String> = chosen.values().map(|(pid, _, _)| pid.to_string()).collect();
    let cwds = if pids.is_empty() {
        Default::default()
    } else {
        crate::throttle::spawn_slot().await;
        Command::new("lsof")
            .args(["-a", "-p", &pids.join(","), "-d", "cwd", "-Fpn"])
            .stdin(Stdio::null())
            .output()
            .await
            .map(|o| parse_lsof_cwds(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
    };
    let now = chrono::Utc::now();
    chosen
        .into_iter()
        .map(|(tty, (pid, command, etime))| {
            let info = TtyInfo {
                pid: Some(pid),
                command,
                cwd: cwds.get(&pid).cloned(),
                started: etime.map(|e| now - chrono::Duration::seconds(e)),
            };
            (tty, info)
        })
        .collect()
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
    fn long_tab_commands_run_from_a_launcher() {
        assert_eq!(typed_launch("echo hi").unwrap(), "echo hi");
        let arg = "x".repeat(1500);
        let line = format!("printf %s {}", shell_quote(&format!("You {arg}")));
        let path = std::env::temp_dir().join(format!("iterm-launch-{}.sh", std::process::id()));
        std::fs::write(&path, launcher_script(&line)).unwrap();
        let out = std::process::Command::new("/bin/sh")
            .arg(&path)
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("You {arg}"));
        assert!(!path.exists(), "launcher removes itself");
    }

    #[test]
    fn parses_a_one_shot_snapshot() {
        let raw = format!(
            "1{f}1{f}A{f}a (claude){f}/dev/ttys001{f}true{f}false{f}line1\nline2{r}1{f}2{f}B{f}zsh{f}/dev/ttys002{f}false{f}true{f}odd{f}screen{r}",
            f = FIELD_SEP,
            r = ROW_SEP
        );
        let s = parse_snapshot(&raw);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].0.id, "A");
        assert_eq!(s[0].1, "line1\nline2");
        assert_eq!(s[1].0.tty, "/dev/ttys002");
        assert_eq!(s[1].1, format!("odd{}screen", FIELD_SEP));
    }

    #[test]
    fn chooses_the_foreground_process_per_tty_from_one_ps() {
        let ps = "  10 ttys001  Ss   01:00:00 -zsh\n  11 ttys001  S+   59:00 claude --resume x\n  20 ttys002  Ss+  05:00 -zsh\n  30 ??       S    1-00:00:00 launchd\n  40 ttys009  S+   00:01 vim\n";
        let want: std::collections::HashSet<String> =
            ["ttys001".to_string(), "ttys002".to_string()].into();
        let c = choose_foreground(ps, &want);
        assert_eq!(c.len(), 2);
        assert_eq!(c["ttys001"].0, 11);
        assert_eq!(c["ttys001"].1, "claude --resume x");
        assert_eq!(c["ttys001"].2, Some(59 * 60));
        assert_eq!(c["ttys002"].0, 20);
    }

    #[test]
    fn parses_batched_lsof_cwds() {
        let out = "p11\nfcwd\nn/Users/x/repo\np20\nfcwd\nn/Users/x\n";
        let m = parse_lsof_cwds(out);
        assert_eq!(m[&11], "/Users/x/repo");
        assert_eq!(m[&20], "/Users/x");
    }

    #[test]
    fn parses_ps_etime() {
        assert_eq!(
            parse_etime("04-06:50:15"),
            Some(4 * 86400 + 6 * 3600 + 50 * 60 + 15)
        );
        assert_eq!(parse_etime("01:02:03"), Some(3723));
        assert_eq!(parse_etime("05:09"), Some(309));
        assert_eq!(parse_etime("x"), None);
    }

    #[test]
    fn quotes_applescript() {
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("/Users/x/repo"), "/Users/x/repo");
    }

    #[test]
    fn detects_text_left_on_input_line() {
        let text = "Review this session for self-improvement findings and report them.";
        // Codex: typed but not submitted, wrapped across lines.
        let codex = "• Ran tests\n\n› Review this session for self-improvement\n  findings and report them.\n\n  ⏎ send   ⌃J newline";
        assert_eq!(still_on_input_line(codex, text), Some(true));
        // Codex collapsed a burst into a paste placeholder.
        assert_eq!(
            still_on_input_line("› [Pasted Content 1204 chars]\n", text),
            Some(true)
        );
        // Claude Code input box, old and new style.
        let claude = "╭────────╮\n│ > Review this session for self-improvement findings and report them. │\n╰────────╯";
        assert_eq!(still_on_input_line(claude, text), Some(true));
        let claude_rules = "────────\n> Review this session for self-improvement findings and report them.\n────────\n  ? for shortcuts";
        assert_eq!(still_on_input_line(claude_rules, text), Some(true));
        // Submitted: the text is in the history, the composer below it is empty.
        let codex_sent = "› Review this session for self-improvement findings and report them.\n\n• Working (3s • esc to interrupt)\n\n› Ask Codex to do anything\n";
        assert_eq!(still_on_input_line(codex_sent, text), Some(false));
        let claude_sent = "> Review this session for self-improvement findings and report them.\n\n⏺ Reading…\n╭──╮\n│ >  │\n╰──╯";
        assert_eq!(still_on_input_line(claude_sent, text), Some(false));
        // Text that only appears in the hint lines below the composer is not in the composer.
        let hints = "› \n\n  Report self-improvement findings ⏎ send\n";
        assert_eq!(
            still_on_input_line(hints, "Report self-improvement findings"),
            Some(false)
        );
        // Nothing to judge: no prompt line, or a text too short to recognise.
        assert_eq!(still_on_input_line("$ ls\nfoo\n", text), None);
        assert_eq!(still_on_input_line(codex, "  "), None);
        assert_eq!(
            still_on_input_line("› \n\n  1 yes ? for shortcuts\n", "yes"),
            None
        );
        // A retry Enter is safe only when the composer holds our text alone.
        assert!(composer_holds_only(codex, text));
        assert!(composer_holds_only(claude, text));
        assert!(composer_holds_only("› [Pasted Content 1204 chars]\n", text));
        let user_typing =
            "› Review this session for self-improvement\n  findings and report them. also che\n";
        assert!(!composer_holds_only(user_typing, text));
    }
}

// ---- Fake backend: a directory standing in for iTerm2, for tests and containers -------------

/// `ITERM_ORCHESTRATOR_ITERM=fake` with `ITERM_ORCHESTRATOR_FAKE_ITERM_DIR=<dir>`:
/// - `<dir>/sessions.json`: `[{id, name, tty, processing, at_prompt, cwd, command, screen}]`,
///   edited by the test to script panes;
/// - `<dir>/writes.jsonl`: one `{id, text, at}` line per write; `write_text(.., true)` records
///   the text and then a lone `"\r"` (Enter), as the real backend sends them;
/// - close removes the entry; open_tab appends one.
#[derive(Debug, Clone)]
pub struct FakeIterm {
    pub dir: std::path::PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FakeSession {
    pub id: String,
    pub name: String,
    pub tty: String,
    pub processing: bool,
    pub at_prompt: bool,
    pub cwd: Option<String>,
    pub command: String,
    pub screen: String,
    #[serde(default)]
    pub started_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl FakeIterm {
    fn path(&self) -> std::path::PathBuf {
        self.dir.join("sessions.json")
    }
    pub(crate) fn load(&self) -> Result<Vec<FakeSession>> {
        let text = std::fs::read_to_string(self.path()).unwrap_or_else(|_| "[]".into());
        serde_json::from_str(&text).context("parse fake sessions.json")
    }
    pub(crate) fn save(&self, v: &[FakeSession]) -> Result<()> {
        let tmp = self.path().with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(v)?)?;
        std::fs::rename(tmp, self.path())?;
        Ok(())
    }
}

impl Iterm for FakeIterm {
    async fn list_sessions(&self) -> Result<Vec<Session>> {
        Ok(self
            .load()?
            .into_iter()
            .enumerate()
            .map(|(i, f)| Session {
                id: f.id,
                window: 1,
                tab: i as i64 + 1,
                name: f.name,
                tty: f.tty,
                processing: f.processing,
                at_prompt: f.at_prompt,
            })
            .collect())
    }
    async fn contents(&self, id: &str) -> Result<String> {
        self.load()?
            .into_iter()
            .find(|f| f.id == id)
            .map(|f| f.screen)
            .ok_or_else(|| anyhow!("session not found"))
    }
    async fn write_text(&self, id: &str, text: &str, newline: bool) -> Result<()> {
        use std::io::Write;
        if !self.load()?.iter().any(|f| f.id == id) {
            return Err(anyhow!("session not found"));
        }
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("writes.jsonl"))?;
        let keys: &[&str] = if newline { &[text, ENTER] } else { &[text] };
        for k in keys {
            writeln!(
                f,
                "{}",
                serde_json::json!({ "id": id, "text": k, "at": chrono::Utc::now().to_rfc3339() })
            )?;
        }
        Ok(())
    }
    async fn close_session(&self, id: &str) -> Result<()> {
        let mut v = self.load()?;
        v.retain(|f| f.id != id);
        self.save(&v)
    }
    async fn select_session(&self, _id: &str) -> Result<()> {
        Ok(())
    }
    async fn open_tab(&self, dir: &str, command: &str, name: Option<&str>) -> Result<String> {
        let mut v = self.load()?;
        // Number past the highest existing fake id: closed tabs leave gaps.
        let next = v
            .iter()
            .filter_map(|f| f.id.strip_prefix("FAKE-")?.parse::<usize>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let id = format!("FAKE-{next:04}");
        v.push(FakeSession {
            id: id.clone(),
            name: name.unwrap_or("tab").into(),
            tty: format!("/dev/fake{}", v.len()),
            at_prompt: true,
            cwd: Some(dir.into()),
            command: command.into(),
            ..Default::default()
        });
        self.save(&v)?;
        Ok(id)
    }
    async fn is_running(&self) -> bool {
        self.path().exists()
    }
    async fn snapshot(&self) -> Result<Vec<(Session, String)>> {
        let screens: std::collections::HashMap<String, String> =
            self.load()?.into_iter().map(|f| (f.id, f.screen)).collect();
        Ok(self
            .list_sessions()
            .await?
            .into_iter()
            .map(|s| {
                let screen = screens.get(&s.id).cloned().unwrap_or_default();
                (s, screen)
            })
            .collect())
    }
    async fn inspect_all(
        &self,
        sessions: &[Session],
    ) -> std::collections::HashMap<String, TtyInfo> {
        let mut out = std::collections::HashMap::new();
        for s in sessions {
            out.insert(s.id.clone(), self.inspect(s).await);
        }
        out
    }
    async fn inspect(&self, s: &Session) -> TtyInfo {
        let f = self
            .load()
            .ok()
            .and_then(|v| v.into_iter().find(|f| f.id == s.id));
        TtyInfo {
            pid: None,
            command: f.as_ref().map(|f| f.command.clone()).unwrap_or_default(),
            started: f.as_ref().and_then(|f| f.started_at),
            cwd: f.and_then(|f| f.cwd),
        }
    }
}

/// The adapter the daemon runs: AppleScript by default, the fake directory when `ITERM_ORCHESTRATOR_ITERM=fake`.
#[derive(Debug, Clone)]
pub enum Backend {
    AppleScript(AppleScriptIterm),
    Fake(FakeIterm),
}

impl Backend {
    pub fn from_env() -> Self {
        if std::env::var("ITERM_ORCHESTRATOR_ITERM").as_deref() == Ok("fake") {
            let dir = std::env::var("ITERM_ORCHESTRATOR_FAKE_ITERM_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| crate::config::home_dir().join("fake-iterm"));
            let _ = std::fs::create_dir_all(&dir);
            Backend::Fake(FakeIterm { dir })
        } else {
            Backend::AppleScript(AppleScriptIterm)
        }
    }
}

macro_rules! delegate {
    ($self:ident, $b:ident => $e:expr) => {
        match $self {
            Backend::AppleScript($b) => $e,
            Backend::Fake($b) => $e,
        }
    };
}

impl Iterm for Backend {
    async fn list_sessions(&self) -> Result<Vec<Session>> {
        delegate!(self, b => b.list_sessions().await)
    }
    async fn contents(&self, id: &str) -> Result<String> {
        delegate!(self, b => b.contents(id).await)
    }
    async fn write_text(&self, id: &str, text: &str, newline: bool) -> Result<()> {
        delegate!(self, b => b.write_text(id, text, newline).await)
    }
    async fn close_session(&self, id: &str) -> Result<()> {
        delegate!(self, b => b.close_session(id).await)
    }
    async fn select_session(&self, id: &str) -> Result<()> {
        delegate!(self, b => b.select_session(id).await)
    }
    async fn open_tab(&self, dir: &str, command: &str, name: Option<&str>) -> Result<String> {
        delegate!(self, b => b.open_tab(dir, command, name).await)
    }
    async fn is_running(&self) -> bool {
        delegate!(self, b => b.is_running().await)
    }
    async fn inspect(&self, s: &Session) -> TtyInfo {
        delegate!(self, b => b.inspect(s).await)
    }
    async fn snapshot(&self) -> Result<Vec<(Session, String)>> {
        delegate!(self, b => b.snapshot().await)
    }
    async fn inspect_all(
        &self,
        sessions: &[Session],
    ) -> std::collections::HashMap<String, TtyInfo> {
        delegate!(self, b => b.inspect_all(sessions).await)
    }
}

#[cfg(test)]
mod fake_tests {
    use super::*;

    #[tokio::test]
    async fn fake_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let f = FakeIterm {
            dir: dir.path().to_path_buf(),
        };
        f.save(&[FakeSession {
            id: "A".into(),
            name: "x (claude)".into(),
            screen: "hi".into(),
            cwd: Some("/r".into()),
            ..Default::default()
        }])
        .unwrap();
        assert_eq!(f.list_sessions().await.unwrap().len(), 1);
        assert_eq!(f.contents("A").await.unwrap(), "hi");
        f.write_text("A", "yes", true).await.unwrap();
        let writes: Vec<String> = std::fs::read_to_string(dir.path().join("writes.jsonl"))
            .unwrap()
            .lines()
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l).unwrap()["text"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect();
        assert_eq!(writes, ["yes", ENTER], "text and Enter are separate writes");
        assert!(f.write_text("B", "no", true).await.is_err());
        let id = f
            .open_tab("/w", "claude --resume s", Some("n"))
            .await
            .unwrap();
        assert_eq!(
            f.inspect(&f.list_sessions().await.unwrap()[1])
                .await
                .cwd
                .as_deref(),
            Some("/w")
        );
        f.close_session(&id).await.unwrap();
        assert_eq!(f.list_sessions().await.unwrap().len(), 1);
    }
}
