//! Configuration and the `~/.iterm-orchestrator` home layout.
//!
//! ```text
//! ~/.iterm-orchestrator/
//!   config.toml        daemon, watcher, policy, agent, contact, docker settings
//!   CLAUDE.md          the orchestrator agent's standing instructions (also AGENTS.md for codex)
//!   prompts/<name>.md  what gets typed into a pane, or handed to the agent, for each action
//!   actions/<name>.toml  the state-machine actions: when they fire, what satisfies them, how they act
//!   sessions/<id>.json one record per agent session (state machine, project, closure, harvest)
//!   projects/<key>.json one record per project, deduped by GitHub repository; worktrees subsumed
//!   self-improvement/  its own git repository: the cross-project wiki, per-project findings,
//!                      daily rundowns. The orchestrator agent writes it; the daemon commits it.
//!   memory.md          short operational memory the orchestrator agent reads and writes
//!   restarts.jsonl     every docker / iTerm2 / mac restart the orchestrator performed
//!   iterm-orchestrator.sqlite         the event ledger
//!   agent/             persisted orchestrator agent session ids, mcp.json
//!   logs/
//! ```

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
    pub self_improvement: SelfImprovementConfig,
    /// `[[schedule]]` entries: the always-on agent's runs.
    #[serde(rename = "schedule")]
    pub schedules: Vec<ScheduleSpec>,
    #[serde(skip)]
    pub prompts: Prompts,
}

/// One scheduled agent run. Exactly one of `every` (a duration, e.g. "1h") or `at` (local
/// "HH:MM", daily; slots from prior days are skipped) is set.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ScheduleSpec {
    pub name: String,
    pub every: Option<String>,
    pub at: Option<String>,
    /// Prompt in `prompts/` for the main run.
    pub prompt: String,
    /// When set, first run this prompt once per registered project with activity since its last
    /// review (fresh agent each), then the main prompt.
    pub per_project_prompt: Option<String>,
    pub timeout_secs: u64,
    pub enabled: bool,
    /// Model for this schedule's runs (else `agent.model`, else the provider's default).
    pub model: Option<String>,
    /// Schedules whose clock restarts when this one runs (the daily run covers the 3-hourly check).
    pub resets: Vec<String>,
}

impl Default for ScheduleSpec {
    fn default() -> Self {
        Self {
            name: String::new(),
            every: None,
            at: None,
            prompt: String::new(),
            per_project_prompt: None,
            timeout_secs: 900,
            enabled: true,
            model: None,
            resets: vec![],
        }
    }
}

/// One agent session every three hours, and one at 21:00 that also does the per-project
/// reviews (`per_project_prompt` would instead fan out one extra headless run per project).
pub fn default_schedules() -> Vec<ScheduleSpec> {
    vec![
        ScheduleSpec {
            name: "check".into(),
            every: Some("3h".into()),
            prompt: "periodic_check".into(),
            timeout_secs: 1200,
            ..Default::default()
        },
        ScheduleSpec {
            name: "daily".into(),
            at: Some("21:00".into()),
            prompt: "daily_rundown".into(),
            timeout_secs: 2400,
            resets: vec!["check".into()],
            ..Default::default()
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SelfImprovementConfig {
    /// Optional git remote the self-improvement repository is pushed to after each commit.
    pub remote: Option<String>,
    /// Cap on per-project reviews in one nightly run (most recently active first).
    pub max_projects_per_night: usize,
}

impl Default for SelfImprovementConfig {
    fn default() -> Self {
        Self {
            remote: None,
            max_projects_per_night: 12,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfig {
    /// Listen address. Loopback by default; `0.0.0.0` only inside a container.
    pub bind: String,
    pub port: u16,
    pub token: String,
}

/// Floor on the pane poll interval, whatever the config says (issue #39: a 3 s poll spawned
/// ~2 GUI `osascript` processes a second and WindowServer died after 41 h of it).
pub const MIN_POLL_SECS: u64 = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WatcherConfig {
    /// Seconds between pane polls (default 60, floor [`MIN_POLL_SECS`]). Hooks carry agent
    /// state as it happens; the poll only catches what hooks can't see.
    pub poll_secs: u64,
    pub tail_lines: usize,
    pub stall_secs: u64,
    pub low_entropy_threshold: f64,
    /// Deprecated and ignored: the loop window is [`low_entropy_secs`](Self::low_entropy_secs).
    /// Older configs pin `low_entropy_polls = 100` for a 3 s poll; under the 30 s floor that
    /// would stretch loop detection to 50 min.
    pub low_entropy_polls: u32,
    /// How long a pane must show only low-entropy output (spinners, counters) before it is a
    /// loop. Converted to polls with the effective poll interval (default 300 s).
    pub low_entropy_secs: u64,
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
    /// Notify when a session completes its work, or finishes a turn longer than `notify_turn_secs`.
    pub notify_done: bool,
    pub notify_turn_secs: u64,
    /// Let the agent create worktrees and start agents in new iTerm tabs.
    pub spawn_agents: bool,
    pub max_spawned_per_day: usize,
    /// After typing a prompt and pressing Enter, wait this long, re-read the screen, and press
    /// Enter once more if the text is still on the input line.
    pub submit_verify_ms: u64,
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
    /// `claude`, `codex`, or `command` (run `command` with the task on stdin; used by tests).
    pub provider: String,
    pub model: Option<String>,
    /// How scheduled runs start. `remote`: an interactive Claude Code session with Remote Control,
    /// in a hidden terminal, that you can continue from the Claude app or claude.ai/code; the next
    /// run stops it. `headless`: `claude -p`, one shot, nothing to continue.
    pub mode: String,
    /// `--permission-mode` for agent sessions (`auto`: Claude Code's classifier decides each tool
    /// call; reads and writes across every tracked project are in scope).
    pub permission_mode: String,
    /// `--effort` for agent sessions (low, medium, high, xhigh, max); empty = the CLI default.
    pub effort: String,
    /// Budget guards: scheduled sessions per day, and the spend cap of one headless run.
    pub max_runs_per_day: u32,
    pub max_budget_usd_per_run: f64,
    /// The interactive `iterm-orchestrator agent` resumes one persistent session. Scheduled runs
    /// always start fresh; their memory is the files under ~/.iterm-orchestrator.
    pub persistent_session: bool,
    pub timeout_secs: u64,
    /// Tools pre-approved besides the iterm-orchestrator MCP tools; anything else goes through
    /// `permission_mode`. Every tracked project, Claude Code transcripts and Codex sessions are
    /// passed as --add-dir.
    pub allowed_tools: Vec<String>,
    /// For `provider = "command"`.
    pub command: Vec<String>,
    /// Overrides how a session is asked a question (default: `claude -p --resume <id>
    /// --fork-session`); the prompt is on stdin and `ITERM_ORCHESTRATOR_SESSION` names the session.
    pub query_command: Vec<String>,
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
    /// Channels for the daily rundown, tried in order (the first that delivers wins).
    pub report_channels: Vec<String>,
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
    /// Consecutive failed checks before the user is alerted (Docker is never restarted automatically).
    pub failures_before_frozen: u32,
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
    /// What the action is for; shown to the agent on the agenda.
    pub description: String,
    /// Trigger: `work_completed`, `stop`, `pane_idle`, `session_inactive`, `pane_closed`.
    pub on: String,
    /// Transcript markers: a hint. When any is present the action is recorded satisfied; with
    /// none listed, or none present, the agent decides.
    pub satisfied_by: Vec<String>,
    /// Only fire when every one of these paths exists under the session's cwd.
    pub only_in_repo_with: Vec<String>,
    /// Name of the prompt in `prompts/` typed into the pane (nudge) or given to the agent.
    pub prompt: String,
    /// `agent` (queue it on the agenda for the next scheduled run), `agent_now` (run the agent
    /// immediately), `nudge` (type the prompt into the pane), or `notify`.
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
            description: String::new(),
            on: "work_completed".into(),
            satisfied_by: vec![],
            only_in_repo_with: vec![],
            prompt: String::new(),
            mode: "agent".into(),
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
            self_improvement: SelfImprovementConfig::default(),
            schedules: default_schedules(),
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

impl WatcherConfig {
    /// The poll interval actually used: `poll_secs`, never below [`MIN_POLL_SECS`] against the
    /// real iTerm2. The fake backend (`ITERM_ORCHESTRATOR_ITERM=fake`, the container test graph)
    /// spawns no `osascript`, so it keeps its configured interval (at least 1 s).
    pub fn effective_poll_secs(&self) -> u64 {
        let floor = if std::env::var("ITERM_ORCHESTRATOR_ITERM").as_deref() == Ok("fake") {
            1
        } else {
            MIN_POLL_SECS
        };
        self.poll_secs.max(floor)
    }

    /// Consecutive low-entropy polls that make a loop: `low_entropy_secs` over the effective
    /// poll interval, rounded up, at least 1.
    pub fn low_entropy_window_polls(&self) -> u32 {
        let poll = self.effective_poll_secs();
        (self.low_entropy_secs.div_ceil(poll)).clamp(1, u32::MAX as u64) as u32
    }
}

impl Default for WatcherConfig {
    fn default() -> Self {
        Self {
            poll_secs: 60,
            tail_lines: 80,
            stall_secs: 600,
            low_entropy_threshold: 2.0,
            low_entropy_polls: 5,
            low_entropy_secs: 300,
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
            notify_done: true,
            notify_turn_secs: 600,
            spawn_agents: true,
            max_spawned_per_day: 6,
            submit_verify_ms: 1000,
        }
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            provider: "claude".into(),
            model: None,
            mode: "remote".into(),
            permission_mode: "auto".into(),
            effort: "medium".into(),
            max_runs_per_day: 10,
            max_budget_usd_per_run: 5.0,
            persistent_session: true,
            timeout_secs: 900,
            allowed_tools: ["Read", "Glob", "Grep", "Edit", "Write"]
                .map(String::from)
                .to_vec(),
            command: vec![],
            query_command: vec![],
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
            report_channels: vec!["mail".into(), "notification".into()],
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
            failures_before_frozen: 10,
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
    // Typed into a pane (nudge) or sent to a session (query_session).
    (
        "self_improvement",
        include_str!("../templates/prompts/self_improvement.md"),
    ),
    (
        "self_improvement_query",
        include_str!("../templates/prompts/self_improvement_query.md"),
    ),
    (
        "tickets_opened",
        include_str!("../templates/prompts/tickets_opened.md"),
    ),
    (
        "bug_attribution",
        include_str!("../templates/prompts/bug_attribution.md"),
    ),
    // Given to the orchestrator agent.
    ("closure", include_str!("../templates/prompts/closure.md")),
    (
        "periodic_check",
        include_str!("../templates/prompts/periodic_check.md"),
    ),
    (
        "daily_rundown",
        include_str!("../templates/prompts/daily_rundown.md"),
    ),
    (
        "project_review",
        include_str!("../templates/prompts/project_review.md"),
    ),
    ("synopsis", include_str!("../templates/prompts/synopsis.md")),
    ("orchestrator", include_str!("../templates/orchestrator.md")),
];

/// Fill `{{name}}` placeholders in a prompt.
pub fn render(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        out = out.replace(&format!("{{{{{k}}}}}"), v);
    }
    out
}

/// Keep a file the daemon ships (a prompt, the agent's CLAUDE.md) current. The last shipped text
/// is recorded under `.shipped/`: a file still equal to it is updated in place; one edited since
/// (by the user or the agent) is kept and the new version written beside it as `<file>.new`. A
/// file with no record predates this scheme: it is backed up to `<file>.bak-<time>` and replaced.
pub fn sync_shipped(path: &Path, text: &str) -> Result<()> {
    sync_shipped_in(path, text, &home_dir().join(".shipped"))
}

fn sync_shipped_in(path: &Path, text: &str, records: &Path) -> Result<()> {
    std::fs::create_dir_all(records)?;
    let key = path
        .strip_prefix(home_dir())
        .unwrap_or(path)
        .to_string_lossy()
        .replace('/', "__");
    let record = records.join(key);
    let stale_new = path.with_extension("md.new");
    match std::fs::read_to_string(path) {
        Err(_) => std::fs::write(path, text)?,
        Ok(live) if live == text => {
            let _ = std::fs::remove_file(&stale_new);
        }
        Ok(live) => match std::fs::read_to_string(&record) {
            Ok(prev) if prev == text => {}
            Ok(prev) if prev == live => std::fs::write(path, text)?,
            Ok(_) => {
                std::fs::write(&stale_new, text)?;
                tracing::warn!(
                    "{} was edited; new shipped version at {}",
                    path.display(),
                    stale_new.display()
                );
            }
            Err(_) => {
                let bak = format!(
                    "{}.bak-{}",
                    path.display(),
                    chrono::Local::now().format("%Y%m%d%H%M")
                );
                std::fs::write(&bak, &live)?;
                std::fs::write(path, text)?;
                tracing::info!("replaced pre-record {} (old copy at {bak})", path.display());
            }
        },
    }
    std::fs::write(&record, text)?;
    Ok(())
}

/// The built-in session actions. Every one is judged by the orchestrator agent (`mode = "agent"`):
/// the daemon only records that the trigger fired, with a marker hint, and queues it on the agenda.
pub fn builtin_actions() -> Vec<ActionSpec> {
    vec![
        ActionSpec {
            name: "closure".into(),
            on: "session_inactive".into(),
            description: "The session lost its pane or agent. Ask the user whether they are closing it, and whether to harvest its self-improvement findings; or reopen it.".into(),
            prompt: "closure".into(),
            mode: "agent".into(),
            delay_secs: 0,
            ..Default::default()
        },
        ActionSpec {
            name: "self_improvement".into(),
            on: "work_completed".into(),
            description: "A unit of work finished. Recommend whether this session should run its self-improvement review now.".into(),
            satisfied_by: vec![
                "Skill changes proposed".into(),
                "specs/results/deferred/".into(),
                "SELF-IMPROVEMENT".into(),
            ],
            prompt: "self_improvement".into(),
            mode: "agent".into(),
            ..Default::default()
        },
        ActionSpec {
            name: "tickets_opened".into(),
            on: "work_completed".into(),
            description: "Work finished. Check that follow-up issues and the PR exist; nothing dangling.".into(),
            satisfied_by: vec!["gh issue create".into(), "Created issue".into()],
            prompt: "tickets_opened".into(),
            mode: "agent".into(),
            ..Default::default()
        },
        ActionSpec {
            name: "bug_attribution".into(),
            on: "work_completed".into(),
            description: "tla-spec-dev repository: defects found this session need attribution rows.".into(),
            satisfied_by: vec![
                "attribution.yaml".into(),
                "kind: CATCH".into(),
                "kind: REACH".into(),
                "kind: BLIND".into(),
            ],
            only_in_repo_with: vec!["specs/".into()],
            prompt: "bug_attribution".into(),
            mode: "agent".into(),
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
    pub fn projects_dir() -> PathBuf {
        home_dir().join("projects")
    }
    pub fn self_improvement_dir() -> PathBuf {
        home_dir().join("self-improvement")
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
            Self::projects_dir(),
            Self::agent_dir(),
        ] {
            std::fs::create_dir_all(&d)?;
        }
        for (name, text) in DEFAULT_PROMPTS {
            sync_shipped(&Self::prompts_dir().join(format!("{name}.md")), text)?;
        }
        // Built-in actions are written once each; a deleted file stays deleted only if the user
        // leaves a disabled copy (`enabled = false`).
        for a in builtin_actions() {
            let p = Self::actions_dir().join(format!("{}.toml", a.name));
            if !p.exists() {
                std::fs::write(&p, toml::to_string_pretty(&a)?)?;
            }
        }
        crate::selfimprove::init(&Self::self_improvement_dir())?;
        for f in ["CLAUDE.md", "AGENTS.md"] {
            sync_shipped(
                &home_dir().join(f),
                include_str!("../templates/orchestrator.md"),
            )?;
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
    fn shipped_files_update_unless_edited() {
        let d = tempfile::tempdir().unwrap();
        let (p, rec) = (d.path().join("x.md"), d.path().join(".shipped"));
        let read = |f: &Path| std::fs::read_to_string(f).unwrap();
        std::fs::write(&p, "old").unwrap();
        sync_shipped_in(&p, "v1", &rec).unwrap();
        assert_eq!(read(&p), "v1", "pre-record file replaced");
        assert_eq!(
            std::fs::read_dir(d.path())
                .unwrap()
                .filter(|e| e
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .contains(".bak-"))
                .count(),
            1
        );
        sync_shipped_in(&p, "v2", &rec).unwrap();
        assert_eq!(read(&p), "v2", "unedited file follows the shipped version");
        std::fs::write(&p, "mine").unwrap();
        sync_shipped_in(&p, "v3", &rec).unwrap();
        assert_eq!(read(&p), "mine", "an edit is kept");
        assert_eq!(read(&d.path().join("x.md.new")), "v3");
        sync_shipped_in(&p, "v3", &rec).unwrap();
        assert_eq!(read(&p), "mine", "still kept on the next start");
    }

    #[test]
    fn builtin_actions_have_prompts() {
        let p = Config::load_prompts().unwrap();
        for a in builtin_actions() {
            assert!(p.get(&a.prompt).is_some(), "missing prompt for {}", a.name);
        }
    }

    #[test]
    fn action_spec_round_trips_toml() {
        let a = builtin_actions().remove(3);
        let text = toml::to_string_pretty(&a).unwrap();
        let back: ActionSpec = toml::from_str(&text).unwrap();
        assert_eq!(a, back);
        assert_eq!(back.only_in_repo_with, vec!["specs/".to_string()]);
    }

    #[test]
    fn default_config_round_trips_with_schedules() {
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        assert!(text.contains("[[schedule]]"));
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back.schedules, default_schedules());
        assert_eq!(back.schedules[0].every.as_deref(), Some("3h"));
        assert_eq!(back.schedules[1].at.as_deref(), Some("21:00"));
        assert_eq!(back.schedules[1].resets, vec!["check".to_string()]);
    }

    #[test]
    fn renders_placeholders() {
        assert_eq!(
            render("a {{x}} b {{y}}", &[("x", "1"), ("y", "2")]),
            "a 1 b 2"
        );
    }
}
