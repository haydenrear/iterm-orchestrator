//! Agent hook ingestion. Claude Code (and Codex / Gemini hooks when present) POST their hook
//! payloads to the daemon together with `ITERM_SESSION_ID`, which pins the event to a pane.
//!
//! `ITERM_SESSION_ID` is inherited, so it also reaches agents that are not the tab's own: a
//! `claude -p` run or a fork started from a tool call, the daemon's own runs, Codex's shared
//! app-server. The relay therefore also reports the agent process's terminal (`AgentProc`), and
//! the watcher binds a hook to a tab only when that agent is the tab terminal's foreground job.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::snapshot::Provider;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookEnvelope {
    #[serde(default)]
    pub provider: String,
    /// Raw `ITERM_SESSION_ID` (`w0t4p0:UUID`) or a bare UUID.
    #[serde(default)]
    pub pane: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    /// The agent process that fired the hook; absent from older relays.
    #[serde(default)]
    pub agent: Option<AgentProc>,
}

/// The agent process behind a hook, as the relay found it among its ancestors.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentProc {
    pub pid: u32,
    /// Controlling terminal (`ttys005`); None when it has none (started by a tool call, by the
    /// daemon, or by Codex's app-server).
    #[serde(default)]
    pub tty: Option<String>,
    /// In its terminal's foreground process group.
    #[serde(default)]
    pub foreground: bool,
    /// Inside tmux or screen: its terminal is the multiplexer's pane, not the iTerm tab's.
    #[serde(default)]
    pub multiplexed: bool,
}

/// One process as `ps` reports it.
#[derive(Debug, Clone)]
pub struct ProcInfo {
    pub ppid: u32,
    pub tty: String,
    pub stat: String,
    pub command: String,
}

fn bare_tty(t: &str) -> Option<&str> {
    let t = t.trim().trim_start_matches("/dev/");
    (!t.is_empty() && !t.starts_with('?')).then_some(t)
}

/// Walk up from `start` to the agent process: the nearest ancestor whose program name contains
/// `provider` (`claude`, `codex`), else the nearest one that is not a shell or this relay.
pub fn find_agent(
    start: u32,
    provider: &str,
    lookup: impl Fn(u32) -> Option<ProcInfo>,
) -> Option<AgentProc> {
    let prog = |c: &str| {
        let argv0 = c.split_whitespace().next().unwrap_or("");
        argv0
            .rsplit('/')
            .next()
            .unwrap_or(argv0)
            .trim_start_matches('-')
            .to_string()
    };
    let wrapper = |p: &str| {
        matches!(
            p,
            "sh" | "bash" | "zsh" | "dash" | "fish" | "env" | "timeout"
        ) || p.starts_with("iterm-orchestrator")
    };
    let mut pid = start;
    let mut fallback: Option<AgentProc> = None;
    for _ in 0..10 {
        if pid <= 1 {
            break;
        }
        let Some(info) = lookup(pid) else { break };
        let found = AgentProc {
            pid,
            tty: bare_tty(&info.tty).map(String::from),
            foreground: info.stat.contains('+'),
            multiplexed: false,
        };
        let p = prog(&info.command);
        if !provider.is_empty() && p.contains(provider) {
            return Some(found);
        }
        if fallback.is_none() && !wrapper(&p) {
            fallback = Some(found);
        }
        pid = info.ppid;
    }
    fallback
}

/// Read a hook payload from `input`, giving up after `budget`. Stops at the first complete JSON
/// value, at EOF, or at the deadline, whichever comes first, and returns what it has (the daemon
/// logs a payload that is not JSON). The read runs on its own thread, which is left blocked (and
/// dies with the process) if the writer holds the pipe open: a Codex app-server can, and it kills
/// hooks that outlive 2s (issue #20).
pub fn read_payload<R: std::io::Read + Send + 'static>(
    mut input: R,
    budget: std::time::Duration,
) -> String {
    let deadline = std::time::Instant::now() + budget;
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 64 * 1024];
        loop {
            match input.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(chunk[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut buf = Vec::new();
    let mut scan = JsonEnd::default();
    // The deadline is checked before every chunk, not only while waiting: chunks already queued
    // must not keep the loop going past it.
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(chunk) => {
                let from = buf.len();
                buf.extend_from_slice(&chunk);
                if let Some(end) = scan.feed(&buf[from..], from) {
                    buf.truncate(end);
                    break;
                }
            }
            // EOF (the reader hung up) or the deadline.
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Finds where the JSON object or array a stream starts with ends, one byte at a time, so a
/// payload of n bytes costs O(n) however it is chunked. Hook payloads are objects. A stream that
/// starts with anything else never ends here; it is read to EOF or the deadline.
#[derive(Default)]
struct JsonEnd {
    depth: usize,
    started: bool,
    in_string: bool,
    escaped: bool,
    not_container: bool,
}

impl JsonEnd {
    /// Scan `bytes`, which start at offset `at` in the stream. Returns the end offset (exclusive)
    /// of the first complete value once its closing bracket is seen.
    fn feed(&mut self, bytes: &[u8], at: usize) -> Option<usize> {
        if self.not_container {
            return None;
        }
        for (i, &b) in bytes.iter().enumerate() {
            if !self.started {
                match b {
                    b' ' | b'\t' | b'\r' | b'\n' => continue,
                    b'{' | b'[' => {
                        self.started = true;
                        self.depth = 1;
                        continue;
                    }
                    _ => {
                        self.not_container = true;
                        return None;
                    }
                }
            }
            if self.in_string {
                if self.escaped {
                    self.escaped = false;
                } else if b == b'\\' {
                    self.escaped = true;
                } else if b == b'"' {
                    self.in_string = false;
                }
                continue;
            }
            match b {
                b'"' => self.in_string = true,
                b'{' | b'[' => self.depth += 1,
                b'}' | b']' => {
                    self.depth -= 1;
                    if self.depth == 0 {
                        return Some(at + i + 1);
                    }
                }
                _ => {}
            }
        }
        None
    }
}

/// One process by pid, for the hook's ancestor walk. On macOS it is read in-process (libproc +
/// `KERN_PROCARGS2`), so a hook spawns nothing: hooks run on every agent tool call, and a `ps`
/// per call was a large share of the subprocess churn behind issue #39. Elsewhere (the Linux
/// test container) one `ps` serves the whole walk.
pub fn proc_lookup() -> impl Fn(u32) -> Option<ProcInfo> {
    #[cfg(target_os = "macos")]
    {
        macos::proc_info
    }
    #[cfg(not(target_os = "macos"))]
    {
        let table = ps_table();
        move |pid| table.get(&pid).cloned()
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::ProcInfo;
    use std::mem;

    /// `NODEV`: the process has no controlling terminal.
    const NODEV: u32 = u32::MAX;

    pub fn proc_info(pid: u32) -> Option<ProcInfo> {
        let mut info: libc::proc_bsdinfo = unsafe { mem::zeroed() };
        let size = mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: `info` is a properly sized, writable proc_bsdinfo.
        let n = unsafe {
            libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                size,
            )
        };
        if n != size {
            return None;
        }
        let tty = if info.e_tdev == NODEV {
            "??".to_string()
        } else {
            tty_name(info.e_tdev as libc::dev_t).unwrap_or_else(|| "??".into())
        };
        let foreground = info.e_tdev != NODEV && info.e_tpgid != 0 && info.pbi_pgid == info.e_tpgid;
        let command = argv0(pid).unwrap_or_else(|| {
            let c = &info.pbi_comm;
            let bytes: Vec<u8> = c
                .iter()
                .take_while(|&&b| b != 0)
                .map(|&b| b as u8)
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        });
        Some(ProcInfo {
            ppid: info.pbi_ppid,
            tty,
            stat: if foreground {
                "+".into()
            } else {
                String::new()
            },
            command,
        })
    }

    fn tty_name(dev: libc::dev_t) -> Option<String> {
        // SAFETY: devname returns a pointer to a static buffer or null.
        let p = unsafe { libc::devname(dev, libc::S_IFCHR) };
        if p.is_null() {
            return None;
        }
        let s = unsafe { std::ffi::CStr::from_ptr(p) };
        Some(s.to_string_lossy().into_owned())
    }

    /// The process's argv[0] (`ps -o command=`'s first word), from `KERN_PROCARGS2`:
    /// `argc` (i32), the exec path, NUL padding, then argv.
    fn argv0(pid: u32) -> Option<String> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut size = buf.len();
            // SAFETY: buf is writable for `size` bytes.
            let rc = unsafe {
                libc::sysctl(
                    mib.as_mut_ptr(),
                    3,
                    buf.as_mut_ptr() as *mut libc::c_void,
                    &mut size,
                    std::ptr::null_mut(),
                    0,
                )
            };
            if rc == 0 {
                return parse_procargs(&buf[..size]);
            }
            let grow = std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOMEM)
                && buf.len() < 4 * 1024 * 1024;
            if !grow {
                return None;
            }
            let len = buf.len() * 4;
            buf.resize(len, 0);
        }
    }

    pub(super) fn parse_procargs(buf: &[u8]) -> Option<String> {
        let rest = buf.get(4..)?;
        let mut i = rest.iter().position(|&b| b == 0)?;
        while i < rest.len() && rest[i] == 0 {
            i += 1;
        }
        let end = rest[i..]
            .iter()
            .position(|&b| b == 0)
            .map_or(rest.len(), |p| i + p);
        (end > i).then(|| String::from_utf8_lossy(&rest[i..end]).into_owned())
    }
}

/// The process table, from one `ps` (a hook runs on every tool call; one spawn, not one per
/// ancestor).
#[cfg_attr(target_os = "macos", allow(dead_code))] // tests compare against it
pub fn ps_table() -> std::collections::HashMap<u32, ProcInfo> {
    let Ok(out) = std::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,tty=,stat=,command="])
        .output()
    else {
        return Default::default();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let pid = parts.next()?.parse().ok()?;
            let ppid = parts.next()?.parse().ok()?;
            let tty = parts.next()?.to_string();
            let stat = parts.next()?.to_string();
            let command = parts.collect::<Vec<_>>().join(" ");
            Some((
                pid,
                ProcInfo {
                    ppid,
                    tty,
                    stat,
                    command,
                },
            ))
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentEvent {
    pub at: DateTime<Utc>,
    pub provider: Provider,
    pub pane_id: String,
    pub event: String,
    pub session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub cwd: Option<String>,
    pub tool_name: Option<String>,
    pub prompt: Option<String>,
    pub message: Option<String>,
    /// Synthesized by the daemon (Codex rollout tailing), not delivered by a hook.
    #[serde(default)]
    pub synthetic: bool,
    #[serde(default)]
    pub agent: Option<AgentProc>,
}

pub fn normalize_pane_id(raw: &str) -> String {
    raw.rsplit(':').next().unwrap_or(raw).trim().to_uppercase()
}

impl AgentEvent {
    pub fn from_envelope(env: &HookEnvelope, now: DateTime<Utc>) -> Self {
        let p = &env.payload;
        let s = |k: &str| p.get(k).and_then(|v| v.as_str()).map(String::from);
        let event = s("hook_event_name")
            .or_else(|| s("event"))
            .or_else(|| s("type"))
            .unwrap_or_else(|| "unknown".into());
        let transcript_path = s("transcript_path");
        // Codex runs the same plugin hooks; its transcripts are rollouts under ~/.codex.
        let provider = match &transcript_path {
            Some(t) if t.contains("/.codex/") || t.contains("/rollout-") => Provider::Codex,
            _ => Provider::parse(&env.provider),
        };
        AgentEvent {
            at: now,
            provider,
            pane_id: normalize_pane_id(&env.pane),
            event,
            session_id: s("session_id").or_else(|| s("sessionId")),
            transcript_path,
            cwd: s("cwd"),
            tool_name: s("tool_name"),
            prompt: s("prompt").or_else(|| s("user_prompt")),
            message: s("message").or_else(|| s("last_assistant_message")),
            synthetic: false,
            agent: env.agent.clone(),
        }
    }

    /// Whether the agent that fired this hook is the session running in a pane whose terminal is
    /// `pane_tty`: it has a terminal, runs in the foreground of it, and it is the pane's.
    /// `None` when the relay did not say (older relays): the pane id is all there is.
    pub fn runs_in(&self, pane_tty: &str) -> Option<bool> {
        let a = self.agent.as_ref()?;
        let Some(tty) = a.tty.as_deref().and_then(bare_tty) else {
            return Some(false);
        };
        let same_tty = a.multiplexed || bare_tty(pane_tty).map(|p| p == tty).unwrap_or(true);
        Some(a.foreground && same_tty)
    }

    pub fn is_user_prompt(&self) -> bool {
        matches!(
            self.event.as_str(),
            "UserPromptSubmit" | "user_prompt" | "prompt"
        )
    }

    pub fn is_stop(&self) -> bool {
        matches!(
            self.event.as_str(),
            "Stop" | "stop" | "turn_complete" | "SessionEnd"
        )
    }
}

/// (role, text) of one transcript line: Claude Code (`type: user|assistant`, `message.content`) or
/// a Codex rollout (`response_item` messages; `task_complete.last_agent_message`).
pub fn line_turn(v: &serde_json::Value, with_tools: bool) -> Option<(String, String)> {
    let text_of = |content: &serde_json::Value, tools: bool| -> Vec<String> {
        match content {
            serde_json::Value::String(s) => vec![s.clone()],
            serde_json::Value::Array(items) => items
                .iter()
                .filter_map(|i| match i.get("type").and_then(|t| t.as_str()) {
                    Some("text") | Some("input_text") | Some("output_text") => {
                        i.get("text").and_then(|t| t.as_str()).map(String::from)
                    }
                    Some("tool_use") if tools => Some(format!(
                        "[tool_use {}]",
                        i.get("name").and_then(|n| n.as_str()).unwrap_or("?")
                    )),
                    Some("tool_result") if tools => Some("[tool_result]".into()),
                    _ => None,
                })
                .collect(),
            _ => vec![],
        }
    };
    let (role, texts) = match v.get("type").and_then(|t| t.as_str())? {
        r @ ("assistant" | "user") => (
            r.to_string(),
            text_of(v.pointer("/message/content")?, with_tools),
        ),
        "response_item" => {
            let p = v.get("payload")?;
            match (
                p.get("type").and_then(|t| t.as_str()),
                p.get("role").and_then(|r| r.as_str()),
            ) {
                (Some("message"), Some(r @ ("assistant" | "user"))) => {
                    (r.to_string(), text_of(p.get("content")?, with_tools))
                }
                (Some("custom_tool_call") | Some("function_call"), _) if with_tools => (
                    "assistant".into(),
                    vec![format!(
                        "[tool_use {}]",
                        p.get("name").and_then(|n| n.as_str()).unwrap_or("?")
                    )],
                ),
                _ => return None,
            }
        }
        _ => return None,
    };
    let texts: Vec<String> = texts
        .into_iter()
        .filter(|t| !t.trim().is_empty() && !t.starts_with("<environment_context"))
        .collect();
    (!texts.is_empty()).then(|| (role, texts.join("\n")))
}

/// Last assistant text in a Claude Code JSONL transcript. Reads only the tail of the file.
pub fn last_assistant_message(path: &str, max_bytes: u64) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(max_bytes);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = String::new();
    f.read_to_string(&mut buf).ok()?;
    let mut last: Option<String> = None;
    for line in buf.lines().skip(if start > 0 { 1 } else { 0 }) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(m) = v
            .pointer("/payload/last_agent_message")
            .and_then(|m| m.as_str())
            .filter(|_| {
                v.pointer("/payload/type").and_then(|t| t.as_str()) == Some("task_complete")
            })
        {
            last = Some(m.to_string());
            continue;
        }
        if let Some((role, text)) = line_turn(&v, false) {
            if role == "assistant" {
                last = Some(text);
            }
        }
    }
    last
}

/// The last `turns` user/assistant text turns of a Claude Code JSONL transcript.
pub fn transcript_turns(path: &str, turns: usize, max_bytes: u64) -> Vec<(String, String)> {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return vec![];
    };
    let Ok(meta) = f.metadata() else {
        return vec![];
    };
    let start = meta.len().saturating_sub(max_bytes);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return vec![];
    }
    let mut buf = String::new();
    if f.read_to_string(&mut buf).is_err() {
        return vec![];
    }
    let mut out: Vec<(String, String)> = Vec::new();
    for line in buf.lines().skip(if start > 0 { 1 } else { 0 }) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if let Some(turn) = line_turn(&v, true) {
            out.push(turn);
        }
    }
    let keep = out.len().saturating_sub(turns);
    out.drain(..keep);
    out
}

/// Whether any marker string appears in the transcript tail (cheap substring scan).
pub fn transcript_contains(path: &str, markers: &[String], max_bytes: u64) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = f.metadata() else { return false };
    let start = meta.len().saturating_sub(max_bytes);
    if f.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    if f.read_to_end(&mut buf).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    markers
        .iter()
        .any(|m| !m.is_empty() && text.contains(m.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Yields `data` once, then blocks forever: a writer that holds the pipe open.
    struct HeldOpen(Option<Vec<u8>>);
    impl std::io::Read for HeldOpen {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            match self.0.take() {
                Some(d) => {
                    buf[..d.len()].copy_from_slice(&d);
                    Ok(d.len())
                }
                None => loop {
                    std::thread::park();
                },
            }
        }
    }

    #[test]
    fn payload_read_stops_at_the_first_json_value_while_stdin_stays_open() {
        let t = std::time::Instant::now();
        let got = read_payload(
            HeldOpen(Some(
                b"{\"hook_event_name\":\"PostToolUse\"}\n{\"x\":1}".to_vec(),
            )),
            std::time::Duration::from_secs(5),
        );
        assert!(t.elapsed() < std::time::Duration::from_millis(500));
        assert_eq!(got, r#"{"hook_event_name":"PostToolUse"}"#);
    }

    #[test]
    fn payload_read_gives_up_at_the_deadline_on_a_partial_value() {
        let t = std::time::Instant::now();
        let got = read_payload(
            HeldOpen(Some(b"{\"hook_event".to_vec())),
            std::time::Duration::from_millis(150),
        );
        let took = t.elapsed();
        assert!(
            took >= std::time::Duration::from_millis(150)
                && took < std::time::Duration::from_secs(1)
        );
        assert_eq!(got, r#"{"hook_event"#);
    }

    /// Yields `data` in `chunk`-sized reads, then blocks forever.
    struct Chunked(Vec<u8>, usize);
    impl std::io::Read for Chunked {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.0.is_empty() {
                loop {
                    std::thread::park();
                }
            }
            let n = self.1.min(buf.len()).min(self.0.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0.drain(..n);
            Ok(n)
        }
    }

    /// A 4 MB payload in 16 KB writes, every one holding a `}`, with stdin held open. The old
    /// re-parse per chunk took more than 2s for this (review of PR #24); a linear scan is quick.
    #[test]
    fn a_large_chunked_payload_is_read_whole_and_fast() {
        let body = r#"{"a":{"b":1},"s":"}]\"{"}"#.repeat(4 << 20 >> 5);
        let payload = format!(r#"{{"hook_event_name":"PostToolUse","tool_response":[{body}]}}"#)
            .replace("}{", "},{");
        let mut input = payload.clone().into_bytes();
        input.extend_from_slice(b"\n{\"next\":1}");
        let t = std::time::Instant::now();
        let got = read_payload(Chunked(input, 16 << 10), std::time::Duration::from_secs(10));
        assert!(
            t.elapsed() < std::time::Duration::from_millis(500),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(got.len(), payload.len());
        assert!(serde_json::from_str::<serde_json::Value>(&got).is_ok());
    }

    #[test]
    fn the_scan_finds_the_end_of_the_first_value_across_chunks() {
        let (a, b) = (br#"  {"a":"x}\"","b":["#, br#"1,{"c":2}]}  {"#);
        let mut s = JsonEnd::default();
        assert_eq!(s.feed(a, 0), None);
        let end = s.feed(b, a.len()).unwrap();
        let whole = [&a[..], &b[..]].concat();
        assert_eq!(&whole[end..], b"  {");
        assert!(serde_json::from_slice::<serde_json::Value>(&whole[..end]).is_ok());
        let mut scalar = JsonEnd::default();
        assert_eq!(scalar.feed(b"\"just a string\"", 0), None);
    }

    #[test]
    fn payload_read_returns_everything_at_eof() {
        let got = read_payload(&b"not json"[..], std::time::Duration::from_secs(5));
        assert_eq!(got, "not json");
    }

    #[test]
    fn normalizes_pane_ids() {
        assert_eq!(normalize_pane_id("w0t4p0:abc-DEF"), "ABC-DEF");
        assert_eq!(normalize_pane_id("ABC"), "ABC");
    }

    #[test]
    fn envelope_to_event() {
        let env = HookEnvelope {
            provider: "claude".into(),
            pane: "w0t1p0:X".into(),
            payload: serde_json::json!({
                "hook_event_name": "Stop",
                "session_id": "s1",
                "transcript_path": "/tmp/t.jsonl",
                "cwd": "/repo"
            }),
            agent: None,
        };
        let ev = AgentEvent::from_envelope(&env, Utc::now());
        assert!(ev.is_stop());
        assert_eq!(ev.pane_id, "X");
        assert_eq!(ev.cwd.as_deref(), Some("/repo"));
        assert_eq!(ev.provider, Provider::Claude);
    }

    fn procs<'a>(
        table: &'a [(u32, u32, &'a str, &'a str, &'a str)],
    ) -> impl Fn(u32) -> Option<ProcInfo> + 'a {
        move |pid| {
            table.iter().find(|r| r.0 == pid).map(|r| ProcInfo {
                ppid: r.1,
                tty: r.2.into(),
                stat: r.3.into(),
                command: r.4.into(),
            })
        }
    }

    #[test]
    fn finds_the_agent_behind_a_hook() {
        // The tab's own claude: hook relay <- sh <- claude (foreground on ttys005) <- -zsh
        let tab = [
            (
                40,
                30,
                "??",
                "S",
                "/Users/x/.skill-manager/bin/cli/iterm-orchestrator hook claude",
            ),
            (
                30,
                20,
                "??",
                "S",
                "/bin/sh -c hooks/iterm-orchestrator-hook.sh claude",
            ),
            (20, 10, "ttys005", "S+", "claude"),
            (10, 1, "ttys005", "Ss", "-zsh"),
        ];
        let a = find_agent(40, "claude", procs(&tab)).unwrap();
        assert_eq!(
            (a.pid, a.tty.as_deref(), a.foreground),
            (20, Some("ttys005"), true)
        );
        // A `claude -p` run from the parent's Bash tool: no terminal (the tool shell is setsid).
        let child = [
            (41, 31, "??", "S", "iterm-orchestrator hook claude"),
            (31, 21, "??", "S", "claude -p --permission-mode plan hi"),
            (21, 20, "??", "Ss", "/bin/zsh -c claude -p hi"),
            (20, 10, "ttys005", "S+", "claude"),
        ];
        let a = find_agent(41, "claude", procs(&child)).unwrap();
        assert_eq!((a.pid, a.tty.clone()), (31, None));
        // An npm install shows up as node: the nearest non-wrapper still counts.
        let node = [
            (42, 32, "??", "S", "iterm-orchestrator hook claude"),
            (32, 10, "ttys002", "S+", "node /opt/cli.js"),
        ];
        assert_eq!(find_agent(42, "codex", procs(&node)).unwrap().pid, 32);
        assert!(find_agent(1, "claude", procs(&tab)).is_none());
    }

    #[test]
    fn ps_table_reads_this_process() {
        let me = ps_table().remove(&std::process::id()).unwrap();
        assert_eq!(me.ppid, std::os::unix::process::parent_id());
        assert!(!me.stat.is_empty() && !me.command.is_empty());
    }

    /// The in-process lookup agrees with `ps` on every ancestor of this test process: parent,
    /// tty, foreground flag and argv[0] (what `find_agent` matches on).
    #[cfg(target_os = "macos")]
    #[test]
    fn in_process_lookup_matches_ps_for_the_ancestor_chain() {
        let table = ps_table();
        let lookup = proc_lookup();
        let mut pid = std::process::id();
        let mut seen = 0;
        while pid > 1 && seen < 10 {
            let (Some(ps), Some(me)) = (table.get(&pid), lookup(pid)) else {
                break;
            };
            assert_eq!(me.ppid, ps.ppid, "ppid of {pid}");
            assert_eq!(me.tty, ps.tty, "tty of {pid}");
            assert_eq!(me.stat.contains('+'), ps.stat.contains('+'), "fg of {pid}");
            let argv0 = |c: &str| c.split_whitespace().next().unwrap_or("").to_string();
            assert_eq!(argv0(&me.command), argv0(&ps.command), "argv0 of {pid}");
            seen += 1;
            pid = me.ppid;
        }
        assert!(seen >= 2, "walked {seen} ancestors");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parses_procargs2() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend_from_slice(b"/opt/bin/node\0\0\0\0claude\0--resume\0x\0");
        assert_eq!(macos::parse_procargs(&buf).as_deref(), Some("claude"));
        assert_eq!(macos::parse_procargs(&[0, 0]), None);
    }

    #[test]
    fn a_hook_runs_in_a_pane_only_from_its_foreground_agent() {
        let ev = |agent: Option<AgentProc>| {
            let mut e = AgentEvent::from_envelope(
                &HookEnvelope {
                    provider: "claude".into(),
                    pane: "w0t1p0:X".into(),
                    payload: serde_json::json!({"hook_event_name": "PostToolUse", "session_id": "s"}),
                    agent: None,
                },
                Utc::now(),
            );
            e.agent = agent;
            e
        };
        let proc_ = |tty: Option<&str>, fg: bool| {
            Some(AgentProc {
                pid: 2,
                tty: tty.map(String::from),
                foreground: fg,
                multiplexed: false,
            })
        };
        // claude inside tmux in the tab: the tmux pane's tty, flagged by the relay.
        let tmux = Some(AgentProc {
            pid: 3,
            tty: Some("ttys012".into()),
            foreground: true,
            multiplexed: true,
        });
        assert_eq!(ev(tmux).runs_in("/dev/ttys005"), Some(true), "tmux pane");
        let tmux_child = Some(AgentProc {
            pid: 4,
            tty: None,
            foreground: false,
            multiplexed: true,
        });
        assert_eq!(ev(tmux_child).runs_in("/dev/ttys005"), Some(false));
        assert_eq!(
            ev(None).runs_in("/dev/ttys005"),
            None,
            "older relay: trust the pane"
        );
        assert_eq!(
            ev(proc_(Some("ttys005"), true)).runs_in("/dev/ttys005"),
            Some(true)
        );
        assert_eq!(
            ev(proc_(None, false)).runs_in("/dev/ttys005"),
            Some(false),
            "no terminal: a child"
        );
        assert_eq!(
            ev(proc_(Some("??"), false)).runs_in("/dev/ttys005"),
            Some(false)
        );
        assert_eq!(
            ev(proc_(Some("ttys009"), true)).runs_in("/dev/ttys005"),
            Some(false),
            "another terminal"
        );
        assert_eq!(
            ev(proc_(Some("ttys005"), false)).runs_in("/dev/ttys005"),
            Some(false),
            "background job"
        );
        assert_eq!(
            ev(proc_(Some("ttys005"), true)).runs_in(""),
            Some(true),
            "pane tty unknown"
        );
    }

    #[test]
    fn reads_codex_rollouts() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("rollout-x.jsonl");
        std::fs::write(&p, [
            r#"{"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"system stuff"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"fix the login test"}]}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"gh pr create"}}"#,
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Opened PR #20"}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"task_complete","last_agent_message":"PR #20 open. Closes #20"}}"#,
        ].join("\n") + "\n").unwrap();
        let s = p.to_string_lossy().to_string();
        assert_eq!(
            last_assistant_message(&s, 1 << 20).as_deref(),
            Some("PR #20 open. Closes #20")
        );
        let turns = transcript_turns(&s, 10, 1 << 20);
        assert_eq!(
            turns.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(),
            vec!["user", "assistant", "assistant"]
        );
        assert_eq!(turns[0].1, "fix the login test");
        let env = HookEnvelope {
            provider: "claude".into(),
            pane: "X".into(),
            payload: serde_json::json!({"hook_event_name": "Stop", "transcript_path": s}),
            agent: None,
        };
        assert_eq!(
            AgentEvent::from_envelope(&env, Utc::now()).provider,
            Provider::Codex
        );
    }

    #[test]
    fn reads_last_assistant_message_and_markers() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        let mut f = std::fs::File::create(&p).unwrap();
        writeln!(f, r#"{{"type":"user","message":{{"content":"hi"}}}}"#).unwrap();
        writeln!(
            f,
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"first"}}]}}}}"#
        )
        .unwrap();
        writeln!(f, r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","name":"Bash","input":{{"command":"gh issue create"}}}}]}}}}"#).unwrap();
        writeln!(f, r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Closes #4 merged"}}]}}}}"#).unwrap();
        let s = p.to_string_lossy().to_string();
        assert_eq!(
            last_assistant_message(&s, 1 << 20).as_deref(),
            Some("Closes #4 merged")
        );
        assert!(transcript_contains(
            &s,
            &["gh issue create".into()],
            1 << 20
        ));
        assert!(!transcript_contains(
            &s,
            &["attribution.yaml".into()],
            1 << 20
        ));
    }
}
