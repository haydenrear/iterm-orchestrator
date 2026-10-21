//! Configuration: `~/.iterm-orchestrator/config.toml`, created with defaults on first run.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ORC_HOME") {
        return PathBuf::from(p);
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join(".iterm-orchestrator")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: ServerConfig,
    pub watcher: WatcherConfig,
    pub policy: PolicyConfig,
    pub brain: BrainConfig,
    pub contact: ContactConfig,
    pub invariants: InvariantsConfig,
    pub docker: DockerConfig,
    pub prompts: Prompts,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Loopback port the daemon listens on. Hooks and the `orc` CLI talk to it.
    pub port: u16,
    /// Shared secret hooks must present. Generated on first run.
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WatcherConfig {
    /// Seconds between iTerm2 screen polls.
    pub poll_secs: u64,
    /// Lines of each pane kept in memory for context packs.
    pub tail_lines: usize,
    /// A pane that reports `is processing` with no screen change for this long is "stalled".
    pub stall_secs: u64,
    /// Shannon entropy (bits/char) of new output below which output counts as low-entropy
    /// (spinners, repeated lines, progress bars).
    pub low_entropy_threshold: f64,
    /// How many consecutive low-entropy polls flag a pane as looping.
    pub low_entropy_polls: u32,
    /// Regexes marking a pane as waiting for a human answer.
    pub waiting_patterns: Vec<String>,
    /// Regexes marking a session as having finished a unit of work (ticket, epic, PR).
    pub completion_patterns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    /// Never type into a pane the user has touched within this many seconds.
    pub user_quiet_secs: u64,
    /// `notify`: only tell the user. `nudge`: also type the recommended prompt into an idle pane.
    pub intervention: Intervention,
    /// Close idle, finished panes automatically (compaction). When false the orchestrator only recommends.
    pub auto_compact: bool,
    /// A finished pane must be idle at a shell prompt for this long before compaction.
    pub compact_after_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Intervention {
    Notify,
    Nudge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BrainConfig {
    /// Command used to think. `{prompt}` is replaced, or the prompt is passed on stdin when absent.
    /// Default drives the `claude` CLI headless so the user's existing login is reused.
    pub command: Vec<String>,
    /// Seconds before a think call is abandoned.
    pub timeout_secs: u64,
    /// Minutes between unsolicited recommendation passes. 0 disables.
    pub recommend_every_mins: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContactConfig {
    /// Channels tried in order: `notification`, `imessage`, `mail`, `command`.
    pub channels: Vec<String>,
    /// iMessage handle (phone or email) for the `imessage` channel.
    pub imessage_to: String,
    /// Address for the `mail` channel.
    pub mail_to: String,
    /// External contact command (the contact plugin). Receives subject as $1 and body on stdin.
    pub command: Vec<String>,
    /// Minimum seconds between two contacts on the same key, to avoid spamming.
    pub cooldown_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InvariantsConfig {
    pub self_improvement: bool,
    pub tickets_opened: bool,
    pub bug_attribution: bool,
    pub compaction: bool,
    pub docker_health: bool,
    /// Transcript markers proving the self-improvement review happened.
    pub self_improvement_markers: Vec<String>,
    /// Transcript markers proving tickets were opened.
    pub tickets_opened_markers: Vec<String>,
    /// Transcript markers proving bug attribution rows were written.
    pub bug_attribution_markers: Vec<String>,
    /// Repo markers that identify a tla-spec-dev repository (relative to cwd).
    pub tla_repo_markers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockerConfig {
    pub check_every_secs: u64,
    pub timeout_secs: u64,
    /// Consecutive failed checks before Docker is declared frozen.
    pub failures_before_frozen: u32,
    /// After a Docker restart fails this many times, recommend a machine restart.
    pub restarts_before_reboot: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prompts {
    pub self_improvement: String,
    pub tickets_opened: String,
    pub bug_attribution: String,
    pub system: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            watcher: WatcherConfig::default(),
            policy: PolicyConfig::default(),
            brain: BrainConfig::default(),
            contact: ContactConfig::default(),
            invariants: InvariantsConfig::default(),
            docker: DockerConfig::default(),
            prompts: Prompts::default(),
        }
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            port: 47621,
            token: random_token(),
        }
    }
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            poll_secs: 3,
            tail_lines: 80,
            stall_secs: 600,
            low_entropy_threshold: 2.0,
            low_entropy_polls: 100,
            waiting_patterns: vec![
                r"(?i)\(y/n\)".into(),
                r"(?i)\[y/n\]".into(),
                r"(?i)do you want to proceed".into(),
                r"(?i)do you want to (make|allow|run|continue)".into(),
                r"❯ 1\. Yes".into(),
                r"(?i)press enter to continue".into(),
                r"(?i)esc to cancel".into(),
                r"(?i)allow (once|always|this)".into(),
                r"(?i)permission (needed|required)".into(),
                r"(?i)waiting for (your )?(input|approval|confirmation)".into(),
            ],
            completion_patterns: vec![
                r"skt ticket close".into(),
                r"gh pr merge".into(),
                r"(?i)rebase-merged".into(),
                r"(?i)merged (the )?pr".into(),
                r"(?i)closed (the )?(github )?issue".into(),
                r"Closes #\d+".into(),
                r"(?i)ticket (is )?(complete|done|closed)".into(),
                r"(?i)epic (is )?finali[sz]ed".into(),
                r"close_tickets\.py".into(),
            ],
        }
    }
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            user_quiet_secs: 120,
            intervention: Intervention::Notify,
            auto_compact: false,
            compact_after_secs: 1800,
        }
    }
}

impl Default for BrainConfig {
    fn default() -> Self {
        Self {
            command: vec![
                "claude".into(),
                "-p".into(),
                "--output-format".into(),
                "json".into(),
                "--tools".into(),
                "".into(),
            ],
            timeout_secs: 180,
            recommend_every_mins: 0,
        }
    }
}

impl Default for ContactConfig {
    fn default() -> Self {
        Self {
            channels: vec!["notification".into()],
            imessage_to: String::new(),
            mail_to: String::new(),
            command: vec![],
            cooldown_secs: 900,
        }
    }
}

impl Default for InvariantsConfig {
    fn default() -> Self {
        Self {
            self_improvement: true,
            tickets_opened: true,
            bug_attribution: true,
            compaction: true,
            docker_health: true,
            self_improvement_markers: vec![
                "Skill changes proposed".into(),
                "specs/results/deferred/".into(),
                "self-improvement".into(),
                "SELF-IMPROVEMENT".into(),
            ],
            tickets_opened_markers: vec![
                "gh issue create".into(),
                "Created issue".into(),
                "github.com/".into(),
            ],
            bug_attribution_markers: vec![
                "attribution.yaml".into(),
                "kind: CATCH".into(),
                "kind: REACH".into(),
                "kind: BLIND".into(),
                "kind: PRICE".into(),
                "bug_attribution".into(),
            ],
            tla_repo_markers: vec!["specs/".into(), "test_graph/".into()],
        }
    }
}

impl Default for DockerConfig {
    fn default() -> Self {
        Self {
            check_every_secs: 60,
            timeout_secs: 15,
            failures_before_frozen: 3,
            restarts_before_reboot: 2,
        }
    }
}

impl Default for Prompts {
    fn default() -> Self {
        Self {
            self_improvement: "This session's unit of work is complete. Before anything else, run the tla-spec-dev session review: \
re-read this session for defects found, blind spots, and skill friction; write attribution rows (CATCH / REACH / BLIND / PRICE) \
to specs/results/deferred/<ticket>.yaml; record `## Skill changes proposed`; and open one GitHub issue per self-improvement item \
with the git-issue skill. Finish by listing every file written and every issue opened.".into(),
            tickets_opened: "Work finished but no ticket was opened. Open the follow-up GitHub issues now with the git-issue skill \
(one per deferred finding or self-improvement item) and list their URLs.".into(),
            bug_attribution: "Before closing: this is a tla-spec-dev repository and no bug attribution rows were written. Add CATCH rows \
for every defect found this session (channel, area, pinned_by) and REACH/BLIND rows for anything that could not be checked, per \
skills/spec-double-2/references/bug_attribution.md. Then continue the close-out.".into(),
            system: "You are the iTerm orchestrator: a calm, terse operator who watches every terminal on this Mac. \
You are given a snapshot of each pane (provider, state, recent screen, last message). Answer the question precisely, \
cite panes by name, and never invent output that is not in the snapshot. When asked for recommendations, give at most \
three, each one actionable in a single sentence.".into(),
        }
    }
}

fn random_token() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    format!("{:x}{:x}", nanos ^ (pid << 64), nanos.rotate_left(17) ^ pid)
}

impl Config {
    pub fn path() -> PathBuf {
        home_dir().join("config.toml")
    }

    pub fn db_path() -> PathBuf {
        home_dir().join("orc.sqlite")
    }

    pub fn log_dir() -> PathBuf {
        home_dir().join("logs")
    }

    /// Load the config, writing defaults (with a fresh token) when it does not exist.
    pub fn load_or_init() -> Result<Self> {
        let path = Self::path();
        if path.exists() {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("read {}", path.display()))?;
            let cfg: Config =
                toml::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
            return Ok(cfg);
        }
        let cfg = Config::default();
        cfg.save()?;
        Ok(cfg)
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::create_dir_all(Self::log_dir())?;
        let text = toml::to_string_pretty(self)?;
        std::fs::write(&path, text).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.server.port)
    }
}
