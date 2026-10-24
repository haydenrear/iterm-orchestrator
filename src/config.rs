//! Configuration and the `~/.iterm-orchestrator` home layout.
//!
//! ```text
//! ~/.iterm-orchestrator/
//!   config.toml        daemon, watcher, policy, agent, contact, docker settings
//!   CLAUDE.md          the orchestrator agent's standing instructions (also AGENTS.md for codex)
//!   prompts/<name>.md  what gets typed into a pane, or handed to the agent, for each action
//!   actions/<name>.toml  the state-machine actions: when they fire, what satisfies them, how they act
//!   sessions/<id>.json one record per agent session (state machine, stops, actions, restarts)
//!   memory.md          free-form memory the orchestrator agent reads and writes
//!   restarts.jsonl     every docker / iTerm2 / mac restart the orchestrator performed
//!   iterm-orchestrator.sqlite         the event ledger
//!   agent/             persisted orchestrator agent session ids, mcp.json
//!   logs/
//! ```

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    if let Ok(p) = std::env::var("ITERM_ORCHESTRATOR_HOME") {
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
    pub agent: AgentConfig,
    pub brain: BrainConfig,
    pub contact: ContactConfig,
    pub invariants: InvariantsConfig,
    pub docker: DockerConfig,
    #[serde(skip)]
    pub prompts: Prompts,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Listen address. Loopback by default; `0.0.0.0` only inside a container.
    pub bind: String,
    pub port: u16,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WatcherConfig {
    pub poll_secs: u64,
    pub tail_lines: usize,
    pub stall_secs: u64,
    pub low_entropy_threshold: f64,
    pub low_entropy_polls: u32,
    pub waiting_patterns: Vec<String>,
    pub completion_patterns: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    pub user_quiet_secs: u64,
    pub intervention: Intervention,
    pub auto_compact: bool,
    pub compact_after_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Intervention {
    Notify,
    Nudge,
    Agent,
}

/// The orchestrator agent: a real Claude Code (or Codex) session with the iterm-orchestrator MCP tools.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    /// `claude` or `codex`.
    pub provider: String,
    pub model: Option<String>,
    /// Minutes between scheduled `iterm-orchestrator agent --once` reviews run by the daemon. 0 disables.
    pub every_mins: u64,
    /// Keep one persistent agent session across runs (memory of past decisions).
    pub persistent_session: bool,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BrainConfig {
    pub command: Vec<String>,
    pub timeout_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ContactConfig {
    pub channels: Vec<String>,
    pub imessage_to: String,
    pub mail_to: String,
    pub command: Vec<String>,
    pub cooldown_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InvariantsConfig {
    pub compaction: bool,
    pub docker_health: bool,
    /// Repo markers that identify a tla-spec-dev repository (relative to cwd).
    pub tla_repo_markers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockerConfig {
    pub check_every_secs: u64,
    pub timeout_secs: u64,
    pub failures_before_frozen: u32,
    pub restarts_before_reboot: u32,
}

/// Prompt texts, loaded from `~/.iterm-orchestrator/prompts/*.md` (defaults written on first run).
#[derive(Debug, Clone, Default)]
pub struct Prompts {
    pub by_name: std::collections::BTreeMap<String, String>,
}

impl Prompts {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.by_name.get(name).map(String::as_str)
    }
}

/// One state-machine action, from `~/.iterm-orchestrator/actions/<name>.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ActionSpec {
    pub name: String,
    /// Trigger: `work_completed`, `stop`, `pane_idle`, `pane_closed`.
    pub on: String,
    /// Transcript markers; when any is present the action is already satisfied.
    pub satisfied_by: Vec<String>,
    /// Only fire when every one of these paths exists under the session's cwd.
    pub only_in_repo_with: Vec<String>,
    /// Name of the prompt in `prompts/` typed into the pane (nudge) or given to the agent.
    pub prompt: String,
    /// `notify`, `nudge`, or `agent` (hand the decision to the orchestrator agent).
    pub mode: String,
    /// Seconds to wait after the trigger before judging, so the agent can finish its own close-out.
    pub delay_secs: u64,
    pub once_per_session: bool,
    pub enabled: bool,
}

impl Default for ActionSpec {
    fn default() -> Self {
        Self {
            name: String::new(),
            on: "work_completed".into(),
            satisfied_by: vec![],
            only_in_repo_with: vec![],
            prompt: String::new(),
            mode: "notify".into(),
            delay_secs: 20,
            once_per_session: true,
            enabled: true,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: ServerConfig::default(),
            watcher: WatcherConfig::default(),
            policy: PolicyConfig::default(),
            agent: AgentConfig::default(),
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
            bind: "127.0.0.1".into(),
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

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            provider: "claude".into(),
            model: None,
            every_mins: 30,
            persistent_session: true,
            timeout_secs: 600,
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
            compaction: true,
            docker_health: true,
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

fn random_token() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    format!("{:x}{:x}", nanos ^ (pid << 64), nanos.rotate_left(17) ^ pid)
}

// ---- default prompts and actions, written on first run ------------------------------------

pub const DEFAULT_PROMPTS: &[(&str, &str)] = &[
    ("self_improvement", "This session's unit of work is complete. Before anything else, run the tla-spec-dev session review: \
re-read this session for defects found, blind spots, and skill friction; write attribution rows (CATCH / REACH / BLIND / PRICE) \
to specs/results/deferred/<ticket>.yaml; record `## Skill changes proposed`; and open one GitHub issue per self-improvement item \
with the git-issue skill. Finish by listing every file written and every issue opened.\n"),
    ("tickets_opened", "Work finished but no ticket was opened. Open the follow-up GitHub issues now with the git-issue skill \
(one per deferred finding or self-improvement item) and list their URLs.\n"),
    ("bug_attribution", "Before closing: this is a tla-spec-dev repository and no bug attribution rows were written. Add CATCH rows \
for every defect found this session (channel, area, pinned_by) and REACH/BLIND rows for anything that could not be checked, per \
skills/spec-double-2/references/bug_attribution.md. Then continue the close-out.\n"),
    ("scheduled_review", "Scheduled review. Use the iterm-orchestrator tools: list the sessions and panes, read the transcript tail of any session \
that stopped or completed since your last review, and check each pending action on each session. For every action you judge \
unsatisfied, either nudge the pane (if it is idle and the user is not typing there) or notify the user, then record the outcome \
with set_session_action. Append anything worth remembering to memory. Reply with a short summary.\n"),
    ("orchestrator", include_str!("../templates/orchestrator.md")),
];

pub fn builtin_actions() -> Vec<ActionSpec> {
    vec![
        ActionSpec {
            name: "self_improvement".into(),
            on: "work_completed".into(),
            satisfied_by: vec![
                "Skill changes proposed".into(),
                "specs/results/deferred/".into(),
                "self-improvement".into(),
                "SELF-IMPROVEMENT".into(),
            ],
            prompt: "self_improvement".into(),
            ..Default::default()
        },
        ActionSpec {
            name: "tickets_opened".into(),
            on: "work_completed".into(),
            satisfied_by: vec![
                "gh issue create".into(),
                "Created issue".into(),
                "github.com/".into(),
            ],
            prompt: "tickets_opened".into(),
            ..Default::default()
        },
        ActionSpec {
            name: "bug_attribution".into(),
            on: "work_completed".into(),
            satisfied_by: vec![
                "attribution.yaml".into(),
                "kind: CATCH".into(),
                "kind: REACH".into(),
                "kind: BLIND".into(),
                "kind: PRICE".into(),
                "bug_attribution".into(),
            ],
            only_in_repo_with: vec!["specs/".into()],
            prompt: "bug_attribution".into(),
            ..Default::default()
        },
    ]
}

impl Config {
    pub fn path() -> PathBuf {
        home_dir().join("config.toml")
    }
    pub fn db_path() -> PathBuf {
        home_dir().join("iterm-orchestrator.sqlite")
    }
    pub fn log_dir() -> PathBuf {
        home_dir().join("logs")
    }
    pub fn prompts_dir() -> PathBuf {
        home_dir().join("prompts")
    }
    pub fn actions_dir() -> PathBuf {
        home_dir().join("actions")
    }
    pub fn sessions_dir() -> PathBuf {
        home_dir().join("sessions")
    }
    pub fn agent_dir() -> PathBuf {
        home_dir().join("agent")
    }
    pub fn memory_path() -> PathBuf {
        home_dir().join("memory.md")
    }
    pub fn restarts_path() -> PathBuf {
        home_dir().join("restarts.jsonl")
    }

    /// Load the config, materialising the whole `~/.iterm-orchestrator` layout with defaults when missing.
    pub fn load_or_init() -> Result<Self> {
        let path = Self::path();
        let mut cfg = if path.exists() {
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("read {}", path.display()))?;
            toml::from_str::<Config>(&text).with_context(|| format!("parse {}", path.display()))?
        } else {
            let cfg = Config::default();
            cfg.save()?;
            cfg
        };
        Self::init_layout()?;
        cfg.prompts = Self::load_prompts()?;
        Ok(cfg)
    }

    pub fn init_layout() -> Result<()> {
        for d in [
            Self::log_dir(),
            Self::prompts_dir(),
            Self::actions_dir(),
            Self::sessions_dir(),
            Self::agent_dir(),
        ] {
            std::fs::create_dir_all(&d)?;
        }
        for (name, text) in DEFAULT_PROMPTS {
            let p = Self::prompts_dir().join(format!("{name}.md"));
            if !p.exists() {
                std::fs::write(&p, text)?;
            }
        }
        if std::fs::read_dir(Self::actions_dir())?.next().is_none() {
            for a in builtin_actions() {
                std::fs::write(
                    Self::actions_dir().join(format!("{}.toml", a.name)),
                    toml::to_string_pretty(&a)?,
                )?;
            }
        }
        for f in ["CLAUDE.md", "AGENTS.md"] {
            let p = home_dir().join(f);
            if !p.exists() {
                std::fs::write(&p, include_str!("../templates/orchestrator.md"))?;
            }
        }
        if !Self::memory_path().exists() {
            std::fs::write(Self::memory_path(), "# Orchestrator memory\n\nAppend-only notes the orchestrator agent keeps between runs.\n")?;
        }
        Ok(())
    }

    pub fn load_prompts() -> Result<Prompts> {
        let mut p = Prompts::default();
        for (name, text) in DEFAULT_PROMPTS {
            p.by_name.insert((*name).into(), (*text).into());
        }
        if let Ok(rd) = std::fs::read_dir(Self::prompts_dir()) {
            for e in rd.flatten() {
                let path = e.path();
                if path.extension().and_then(|x| x.to_str()) == Some("md") {
                    if let (Some(stem), Ok(text)) = (
                        path.file_stem().and_then(|s| s.to_str()),
                        std::fs::read_to_string(&path),
                    ) {
                        p.by_name.insert(stem.to_string(), text);
                    }
                }
            }
        }
        Ok(p)
    }

    /// Actions from `~/.iterm-orchestrator/actions/*.toml`; built-ins when the directory is empty or missing.
    pub fn load_actions() -> Vec<ActionSpec> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir(Self::actions_dir()) {
            let mut paths: Vec<_> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("toml"))
                .collect();
            paths.sort();
            for path in paths {
                match std::fs::read_to_string(&path)
                    .map_err(anyhow::Error::from)
                    .and_then(|t| toml::from_str::<ActionSpec>(&t).map_err(Into::into))
                {
                    Ok(mut a) => {
                        if a.name.is_empty() {
                            a.name = path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("action")
                                .to_string();
                        }
                        if a.enabled {
                            out.push(a);
                        }
                    }
                    Err(e) => tracing::warn!("bad action {}: {e:#}", path.display()),
                }
            }
        }
        if out.is_empty() {
            builtin_actions()
        } else {
            out
        }
    }

    pub fn save(&self) -> Result<()> {
        let path = Self::path();
        std::fs::create_dir_all(path.parent().unwrap())?;
        let text = toml::to_string_pretty(self)?;
        std::fs::write(&path, text).with_context(|| format!("write {}", path.display()))?;
        Ok(())
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.server.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_actions_have_prompts() {
        let p = Config::load_prompts().unwrap();
        for a in builtin_actions() {
            assert!(p.get(&a.prompt).is_some(), "missing prompt for {}", a.name);
        }
    }

    #[test]
    fn action_spec_round_trips_toml() {
        let a = builtin_actions().remove(2);
        let text = toml::to_string_pretty(&a).unwrap();
        let back: ActionSpec = toml::from_str(&text).unwrap();
        assert_eq!(a, back);
        assert_eq!(back.only_in_repo_with, vec!["specs/".to_string()]);
    }
}
