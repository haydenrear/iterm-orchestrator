//! Pure, testable pane analysis: provider detection, output entropy, and state classification.
//! The watcher feeds this; nothing here touches iTerm2 or the network.

use chrono::{DateTime, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
    Gemini,
    Shell,
    Unknown,
}

impl Provider {
    pub fn is_agent(self) -> bool {
        matches!(self, Provider::Claude | Provider::Codex | Provider::Gemini)
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Gemini => "gemini",
            Provider::Shell => "shell",
            Provider::Unknown => "unknown",
        }
    }
    pub fn parse(s: &str) -> Provider {
        match s.to_ascii_lowercase().as_str() {
            "claude" => Provider::Claude,
            "codex" => Provider::Codex,
            "gemini" => Provider::Gemini,
            "shell" => Provider::Shell,
            _ => Provider::Unknown,
        }
    }
}

/// Detect the agent from the pane title (agents set `<task> (claude)`) or the foreground command.
pub fn detect_provider(name: &str, foreground_command: &str) -> Provider {
    let n = name.to_ascii_lowercase();
    let c = foreground_command.to_ascii_lowercase();
    let first_word = c.split_whitespace().next().unwrap_or("");
    let bin = first_word.rsplit('/').next().unwrap_or("");
    if n.ends_with("(claude)") || bin == "claude" || c.contains("claude-code") {
        Provider::Claude
    } else if n.ends_with("(codex)") || bin == "codex" {
        Provider::Codex
    } else if n.ends_with("(gemini)") || bin == "gemini" {
        Provider::Gemini
    } else if matches!(
        bin,
        "zsh" | "bash" | "fish" | "sh" | "-zsh" | "-bash" | "login"
    ) || bin.is_empty()
    {
        Provider::Shell
    } else {
        Provider::Unknown
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaneState {
    /// Agent is working and output is changing normally.
    Working,
    /// Agent is up but idle, waiting for the next user prompt.
    IdleAgent,
    /// Plain shell prompt, no agent.
    IdleShell,
    /// A question or permission prompt is on screen.
    WaitingForUser,
    /// `is processing` but the screen has not changed for `stall_secs`.
    Stalled,
    /// Output keeps changing but carries almost no information (spinner loop, repeated lines).
    LowEntropyLoop,
}

impl PaneState {
    pub fn as_str(self) -> &'static str {
        match self {
            PaneState::Working => "working",
            PaneState::IdleAgent => "idle_agent",
            PaneState::IdleShell => "idle_shell",
            PaneState::WaitingForUser => "waiting_for_user",
            PaneState::Stalled => "stalled",
            PaneState::LowEntropyLoop => "low_entropy_loop",
        }
    }
}

/// Shannon entropy in bits per character over `text`. Empty text is 0.
pub fn shannon_entropy(text: &str) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    let mut counts: HashMap<char, usize> = HashMap::new();
    let mut n = 0usize;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        *counts.entry(ch).or_default() += 1;
        n += 1;
    }
    if n == 0 {
        return 0.0;
    }
    counts
        .values()
        .map(|&c| {
            let p = c as f64 / n as f64;
            -p * p.log2()
        })
        .sum()
}

/// The lines in `new` that were not at the tail of `old` — i.e. what scrolled in since last poll.
pub fn new_lines<'a>(old: &str, new: &'a str) -> Vec<&'a str> {
    let old_lines: Vec<&str> = old
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    let new_lines: Vec<&str> = new
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    if old_lines.is_empty() {
        return new_lines;
    }
    // Find the longest suffix of old that is a prefix-aligned window inside new.
    let max = old_lines.len().min(new_lines.len());
    for k in (1..=max).rev() {
        let old_tail = &old_lines[old_lines.len() - k..];
        if let Some(pos) = new_lines.windows(k).position(|w| w == old_tail) {
            return new_lines[pos + k..].to_vec();
        }
    }
    new_lines
}

#[derive(Debug, Clone)]
pub struct Classifier {
    waiting: Vec<Regex>,
    completion: Vec<Regex>,
    pub low_entropy_threshold: f64,
    pub low_entropy_polls: u32,
    pub stall_secs: i64,
}

impl Classifier {
    pub fn new(cfg: &crate::config::WatcherConfig) -> Self {
        let compile = |pats: &[String]| {
            pats.iter()
                .filter_map(|p| {
                    Regex::new(p)
                        .map_err(|e| tracing::warn!("bad regex {p}: {e}"))
                        .ok()
                })
                .collect::<Vec<_>>()
        };
        Self {
            waiting: compile(&cfg.waiting_patterns),
            completion: compile(&cfg.completion_patterns),
            low_entropy_threshold: cfg.low_entropy_threshold,
            low_entropy_polls: cfg.low_entropy_window_polls(),
            stall_secs: cfg.stall_secs as i64,
        }
    }

    pub fn is_waiting(&self, tail: &str) -> bool {
        self.waiting.iter().any(|r| r.is_match(tail))
    }

    pub fn is_completion(&self, text: &str) -> bool {
        self.completion.iter().any(|r| r.is_match(text))
    }

    pub fn classify(&self, p: &PaneHistory, now: DateTime<Utc>) -> PaneState {
        let tail = tail_lines(&p.screen, 12);
        if self.is_waiting(&tail) {
            return PaneState::WaitingForUser;
        }
        if !p.provider.is_agent() {
            return PaneState::IdleShell;
        }
        if !p.processing || p.at_prompt {
            return PaneState::IdleAgent;
        }
        let since_change = (now - p.last_change).num_seconds();
        if since_change >= self.stall_secs {
            return PaneState::Stalled;
        }
        if p.low_entropy_streak >= self.low_entropy_polls {
            return PaneState::LowEntropyLoop;
        }
        PaneState::Working
    }
}

/// Strip the parts of a line that change without carrying information: spinner glyphs,
/// digits, bar characters, and runs of repeated punctuation. Two spinner frames normalize equal.
pub fn normalize_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut last_punct: Option<char> = None;
    for ch in line.chars() {
        let spinner =
            ('\u{2800}'..='\u{28FF}').contains(&ch) || "|/-\\◐◓◑◒⣾⣽⣻⢿⡿⣟⣯⣷✻✶✳✢·".contains(ch);
        if spinner || ch.is_ascii_digit() || ch.is_whitespace() {
            continue;
        }
        if ch.is_ascii_punctuation() || "█▉▊▋▌▍▎▏░▒▓■□▪▫━─═".contains(ch)
        {
            if last_punct == Some(ch) {
                continue;
            }
            last_punct = Some(ch);
        } else {
            last_punct = None;
        }
        out.push(ch);
    }
    out
}

/// Lines present in `new` but not in `old` (whitespace-insensitive), i.e. everything that
/// changed, whether it scrolled in or was redrawn in place.
pub fn delta_lines<'a>(old: &str, new: &'a str) -> Vec<&'a str> {
    let old_set: std::collections::HashSet<&str> = old
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    new.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !old_set.contains(l))
        .collect()
}

pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// What the watcher keeps per pane between polls.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaneHistory {
    pub id: String,
    pub name: String,
    pub tty: String,
    pub window: i64,
    pub tab: i64,
    pub provider: Provider,
    pub cwd: Option<String>,
    pub foreground: String,
    pub processing: bool,
    pub at_prompt: bool,
    pub screen: String,
    pub state: PaneState,
    pub first_seen: DateTime<Utc>,
    pub last_change: DateTime<Utc>,
    pub last_user_input: Option<DateTime<Utc>>,
    pub last_hook_event: Option<String>,
    pub last_hook_at: Option<DateTime<Utc>>,
    pub agent_session_id: Option<String>,
    pub transcript_path: Option<String>,
    pub last_assistant_message: Option<String>,
    pub low_entropy_streak: u32,
    pub last_entropy: f64,
    /// Normalized recent delta lines, for novelty scoring.
    #[serde(skip)]
    pub recent_deltas: std::collections::VecDeque<String>,
    /// Set when a completion pattern fired; cleared when a new user prompt arrives.
    pub completed_at: Option<DateTime<Utc>>,
    pub idle_since: Option<DateTime<Utc>>,
}

impl PaneHistory {
    pub fn new(s: &crate::iterm::Session, now: DateTime<Utc>) -> Self {
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            tty: s.tty.clone(),
            window: s.window,
            tab: s.tab,
            provider: Provider::Unknown,
            cwd: None,
            foreground: String::new(),
            processing: s.processing,
            at_prompt: s.at_prompt,
            screen: String::new(),
            state: PaneState::Working,
            first_seen: now,
            last_change: now,
            last_user_input: None,
            last_hook_event: None,
            last_hook_at: None,
            agent_session_id: None,
            transcript_path: None,
            last_assistant_message: None,
            low_entropy_streak: 0,
            last_entropy: 0.0,
            recent_deltas: std::collections::VecDeque::new(),
            completed_at: None,
            idle_since: None,
        }
    }

    /// Apply a fresh screen read. Returns the lines that scrolled in (for pattern matching).
    ///
    /// Low-entropy detection looks at every changed line, scrolled or redrawn: a poll counts as
    /// low-entropy when the changed text has little character entropy, or when, after stripping
    /// spinner glyphs and digits, most of it was already seen in recent polls (novelty < 0.5).
    pub fn observe(&mut self, screen: String, threshold: f64, now: DateTime<Utc>) -> Vec<String> {
        let fresh: Vec<String> = new_lines(&self.screen, &screen)
            .into_iter()
            .map(String::from)
            .collect();
        let delta: Vec<String> = delta_lines(&self.screen, &screen)
            .into_iter()
            .map(String::from)
            .collect();
        if !delta.is_empty() {
            self.last_change = now;
            let joined = delta.join("\n");
            let e = shannon_entropy(&joined);
            self.last_entropy = e;
            let normalized: Vec<String> = delta.iter().map(|l| normalize_line(l)).collect();
            let seen = normalized
                .iter()
                .filter(|n| n.is_empty() || self.recent_deltas.contains(n))
                .count();
            let novelty = 1.0 - seen as f64 / normalized.len() as f64;
            for n in normalized {
                if !n.is_empty() {
                    self.recent_deltas.push_back(n);
                }
            }
            while self.recent_deltas.len() > 64 {
                self.recent_deltas.pop_front();
            }
            if e < threshold || novelty < 0.5 {
                self.low_entropy_streak += 1;
            } else {
                self.low_entropy_streak = 0;
            }
        } else if screen.trim_end() != self.screen.trim_end() {
            // Only whitespace moved; still a change for stall purposes.
            self.last_change = now;
        }
        self.screen = screen;
        fresh
    }

    pub fn user_recently_active(&self, quiet_secs: i64, now: DateTime<Utc>) -> bool {
        self.last_user_input
            .map(|t| (now - t).num_seconds() < quiet_secs)
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WatcherConfig;
    use crate::iterm::Session;

    fn session() -> Session {
        Session {
            id: "A".into(),
            window: 1,
            tab: 1,
            name: "task (claude)".into(),
            tty: "/dev/ttys000".into(),
            processing: true,
            at_prompt: false,
        }
    }

    #[test]
    fn provider_from_title_or_command() {
        assert_eq!(detect_provider("Fix bug (claude)", "zsh"), Provider::Claude);
        assert_eq!(detect_provider("⠦ thing (codex)", "zsh"), Provider::Codex);
        assert_eq!(
            detect_provider("ttys001", "/opt/homebrew/bin/gemini -m x"),
            Provider::Gemini
        );
        assert_eq!(detect_provider("ttys001", "-zsh"), Provider::Shell);
        assert_eq!(
            detect_provider("ttys001", "node server.js"),
            Provider::Unknown
        );
    }

    #[test]
    fn entropy_low_for_repeats() {
        assert!(shannon_entropy("aaaaaaaa") < 0.1);
        assert!(shannon_entropy("The quick brown fox jumps over the lazy dog 0123456789") > 3.5);
        assert_eq!(shannon_entropy(""), 0.0);
    }

    #[test]
    fn new_lines_detects_scroll() {
        let old = "a\nb\nc\n";
        let new = "b\nc\nd\ne\n";
        assert_eq!(new_lines(old, new), vec!["d", "e"]);
        assert_eq!(new_lines(old, old), Vec::<&str>::new());
        assert_eq!(new_lines("", "x\ny"), vec!["x", "y"]);
    }

    #[test]
    fn classifies_states() {
        let cfg = WatcherConfig::default();
        let c = Classifier::new(&cfg);
        let now = Utc::now();
        let mut p = PaneHistory::new(&session(), now);
        p.provider = Provider::Claude;
        p.observe(
            "thinking...\nreading file".into(),
            c.low_entropy_threshold,
            now,
        );
        assert_eq!(c.classify(&p, now), PaneState::Working);

        p.observe(
            "Do you want to proceed? (y/n)".into(),
            c.low_entropy_threshold,
            now,
        );
        assert_eq!(c.classify(&p, now), PaneState::WaitingForUser);

        p.observe("done.".into(), c.low_entropy_threshold, now);
        let later = now + chrono::Duration::seconds(cfg.stall_secs as i64 + 1);
        assert_eq!(c.classify(&p, later), PaneState::Stalled);

        p.processing = false;
        assert_eq!(c.classify(&p, later), PaneState::IdleAgent);

        p.provider = Provider::Shell;
        assert_eq!(c.classify(&p, later), PaneState::IdleShell);
    }

    #[test]
    fn loop_window_is_time_based_for_legacy_configs() {
        // A pre-#39 config pins a 3 s poll and 100 polls. Under the 30 s floor the loop must
        // still fire after about 300 s, not 100 x 30 s.
        let legacy = WatcherConfig {
            poll_secs: 3,
            low_entropy_polls: 100,
            ..WatcherConfig::default()
        };
        assert_eq!(legacy.effective_poll_secs(), crate::config::MIN_POLL_SECS);
        let polls = legacy.low_entropy_window_polls();
        assert_eq!(polls, 10);
        assert!(polls as u64 * legacy.effective_poll_secs() <= 300);
        assert_eq!(Classifier::new(&legacy).low_entropy_polls, 10);
        // The default (60 s poll) gives 5 polls; a window shorter than a poll gives 1.
        assert_eq!(WatcherConfig::default().low_entropy_window_polls(), 5);
        let tiny = WatcherConfig {
            low_entropy_secs: 1,
            ..WatcherConfig::default()
        };
        assert_eq!(tiny.low_entropy_window_polls(), 1);
    }

    #[test]
    fn low_entropy_loop_after_streak() {
        let cfg = WatcherConfig::default();
        let c = Classifier::new(&cfg);
        let now = Utc::now();
        let mut p = PaneHistory::new(&session(), now);
        p.provider = Provider::Claude;
        let frames = ["⠋", "⠙", "⠹", "⠸"];
        for i in 0..cfg.low_entropy_window_polls() + 2 {
            let screen = format!(
                "● Bash(cargo build)\n{} Thinking… ({}s · ↓ {} tokens)\n",
                frames[i as usize % 4],
                i * 3,
                i * 17
            );
            p.observe(screen, c.low_entropy_threshold, now);
        }
        assert_eq!(c.classify(&p, now), PaneState::LowEntropyLoop);
        // Real output resets the streak.
        p.observe(
            "● Read(src/main.rs)\n  Read 120 lines\n● Edit(src/lib.rs)\n  Updated 3 lines\n".into(),
            c.low_entropy_threshold,
            now,
        );
        assert_eq!(p.low_entropy_streak, 0);
    }

    #[test]
    fn normalizes_spinner_frames() {
        assert_eq!(
            normalize_line("⠙ Thinking… (12s · ↓ 1.2k tokens)"),
            normalize_line("⠸ Thinking… (15s · ↓ 1.9k tokens)")
        );
        assert_eq!(
            normalize_line("[######    ] 60%"),
            normalize_line("[########  ] 80%")
        );
        assert_ne!(
            normalize_line("Read 12 lines"),
            normalize_line("Edit 3 lines")
        );
    }

    #[test]
    fn completion_patterns() {
        let c = Classifier::new(&WatcherConfig::default());
        assert!(c.is_completion("ran skt ticket close ABC-1"));
        assert!(c.is_completion("PR #12 rebase-merged into main"));
        assert!(!c.is_completion("still reading the spec"));
    }
}
