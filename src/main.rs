mod agent;
mod brain;
mod client;
mod config;
mod contact;
mod hooks;
mod install;
mod invariants;
mod iterm;
mod mcp;
mod recovery;
mod reminders;
mod server;
mod session;
mod snapshot;
mod state;
mod watcher;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::sync::Arc;

use crate::brain::Brain;
use crate::config::Config;
use crate::contact::Contact;
use crate::iterm::{Backend, Iterm};
use crate::state::Store;
use crate::watcher::Watcher;

#[derive(Parser)]
#[command(
    name = "iterm-orchestrator",
    version,
    about = "Orchestrator over every iTerm2 agent terminal (home: ~/.iterm-orchestrator)"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the orchestrator daemon (what launchd starts at login).
    Daemon,
    /// Start the daemon if it is not running (used by the Claude Code SessionStart hook).
    Ensure,
    /// Materialise ~/.iterm-orchestrator (config, prompts, actions, CLAUDE.md) without starting anything.
    Init,
    /// Relay an agent hook payload from stdin to the daemon. Never fails the agent.
    Hook { provider: String },
    /// Serve the iterm-orchestrator MCP tools over stdio (used by the orchestrator agent).
    Mcp,
    /// Run the orchestrator agent: a Claude Code / Codex session over ~/.iterm-orchestrator with the iterm-orchestrator tools.
    Agent {
        /// Headless one-shot run instead of an interactive session.
        #[arg(long)]
        once: bool,
        /// The task for a one-shot run (default: the scheduled_review prompt).
        #[arg(long)]
        task: Option<String>,
        /// Start a new agent session instead of resuming the persistent one.
        #[arg(long)]
        fresh: bool,
    },
    /// Show every pane, its state, open findings and pending reminders.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Session records from ~/.iterm-orchestrator/sessions.
    Sessions {
        /// Filter by state: discovered|active|stopped|completed|reviewing|reviewed|closed
        #[arg(long)]
        state: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// One session record in full.
    Session { id: String },
    /// Ask a quick question about the terminals (snapshot only, no tools). Use `agent --once --task` for tool use.
    Ask {
        question: Vec<String>,
        #[arg(long)]
        lines: Option<usize>,
    },
    /// Type a message into a pane (id prefix, name fragment, or 1-based index).
    Send {
        pane: String,
        text: Vec<String>,
        #[arg(long)]
        force: bool,
    },
    /// Type a named prompt from ~/.iterm-orchestrator/prompts/ into an idle pane.
    Nudge { pane: String, prompt: String },
    /// Close a pane (records its last message first).
    Close { pane: String },
    /// Leave a reminder with the orchestrator.
    Remind {
        text: Vec<String>,
        #[arg(long = "in")]
        in_: Option<String>,
        #[arg(long)]
        when: Option<String>,
    },
    /// List pending reminders.
    Reminders,
    /// Delete a reminder by id.
    Forget { id: i64 },
    /// Recover something: docker | iterm | mac.
    Recover {
        target: String,
        #[arg(long)]
        yes: bool,
    },
    /// Recent orchestrator events.
    Events {
        #[arg(long, default_value_t = 30)]
        limit: usize,
    },
    /// Send a test message through the contact channels.
    Notify { subject: String, body: Vec<String> },
    /// Write the launchd plist (and hook relay); optionally wire Claude Code hooks and load the agent.
    Install {
        #[arg(long)]
        apply_hooks: bool,
        #[arg(long)]
        load: bool,
    },
    /// Print the config path and current config.
    Config,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Hook { provider } => return hook_relay(&provider).await,
        Cmd::Init => {
            let _ = Config::load_or_init()?;
            println!("initialised {}", config::home_dir().display());
            return Ok(());
        }
        _ => {}
    }
    let cfg = Config::load_or_init()?;
    match cli.cmd {
        Cmd::Daemon => daemon(cfg).await,
        Cmd::Ensure => ensure(&cfg).await,
        Cmd::Mcp => mcp::serve(&cfg).await,
        Cmd::Agent { once, task, fresh } => {
            let out = agent::run(&cfg, task, once, fresh).await?;
            println!("{out}");
            Ok(())
        }
        Cmd::Config => {
            println!("# {}", Config::path().display());
            print!("{}", toml::to_string_pretty(&cfg)?);
            Ok(())
        }
        Cmd::Install { apply_hooks, load } => install::install(&cfg, apply_hooks, load),
        other => client_cmd(cfg, other).await,
    }
}

/// `iterm-orchestrator hook <provider>`: stdin payload -> daemon. Exit 0 whatever happens; agents must not block.
async fn hook_relay(provider: &str) -> Result<()> {
    use tokio::io::AsyncReadExt;
    let mut payload = String::new();
    let _ = tokio::io::stdin().read_to_string(&mut payload).await;
    if payload.trim().is_empty() {
        return Ok(());
    }
    let Ok(cfg) = Config::load_or_init() else {
        return Ok(());
    };
    let pane = std::env::var("ITERM_SESSION_ID").unwrap_or_default();
    let body = serde_json::json!({ "provider": provider, "pane": pane, "payload": serde_json::from_str::<serde_json::Value>(&payload).unwrap_or(serde_json::Value::String(payload)) });
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(1500))
        .build()?;
    let _ = http
        .post(format!("{}/hook/{provider}", cfg.base_url()))
        .header("x-iterm-orchestrator-token", &cfg.server.token)
        .json(&body)
        .send()
        .await;
    Ok(())
}

async fn ensure(cfg: &Config) -> Result<()> {
    let c = client::Client::new(cfg);
    if c.get::<serde_json::Value>("/status").await.is_ok() {
        println!("iterm-orchestrator daemon running on {}", cfg.base_url());
        return Ok(());
    }
    let plist = dirs::home_dir()
        .unwrap()
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", install::LAUNCHD_LABEL));
    if plist.exists() {
        let uid = unsafe { install::getuid() };
        let st = std::process::Command::new("launchctl")
            .args([
                "kickstart",
                "-k",
                &format!("gui/{uid}/{}", install::LAUNCHD_LABEL),
            ])
            .status();
        if matches!(st, Ok(s) if s.success()) {
            println!("kickstarted launchd agent {}", install::LAUNCHD_LABEL);
            return Ok(());
        }
    }
    let exe = std::env::current_exe()?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(Config::log_dir().join("iterm-orchestrator.log"))?;
    let err = log.try_clone()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("daemon")
        .stdin(std::process::Stdio::null())
        .stdout(log)
        .stderr(err)
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT");
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = cmd.spawn().context("spawn iterm-orchestrator daemon")?;
    println!(
        "started iterm-orchestrator daemon (pid {}) detached; logs in {}",
        child.id(),
        Config::log_dir().display()
    );
    Ok(())
}

async fn client_cmd(cfg: Config, cmd: Cmd) -> Result<()> {
    let c = client::Client::new(&cfg);
    match cmd {
        Cmd::Status { json } => {
            let st: serde_json::Value = c.get("/status").await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
                return Ok(());
            }
            let panes = st["panes"].as_array().cloned().unwrap_or_default();
            println!("{} pane(s)", panes.len());
            for (i, p) in panes.iter().enumerate() {
                let id = p["id"].as_str().unwrap_or("");
                println!(
                    "{:>2}. {:<8} {:<7} {:<17} {}  [{}]",
                    i + 1,
                    &id[..8.min(id.len())],
                    p["provider"].as_str().unwrap_or(""),
                    p["state"].as_str().unwrap_or(""),
                    p["name"].as_str().unwrap_or(""),
                    p["cwd"].as_str().unwrap_or("?")
                );
            }
            let findings = st["findings"].as_array().cloned().unwrap_or_default();
            if !findings.is_empty() {
                println!("\nfindings:");
                for f in findings {
                    println!("  - {}", f.as_str().unwrap_or(""));
                }
            }
            let rem = st["reminders"].as_array().cloned().unwrap_or_default();
            if !rem.is_empty() {
                println!("\nreminders:");
                for r in rem {
                    println!(
                        "  #{} {}  due={} when={}",
                        r["id"],
                        r["text"].as_str().unwrap_or(""),
                        r["due_at"].as_str().unwrap_or("-"),
                        r["condition"].as_str().unwrap_or("-")
                    );
                }
            }
            Ok(())
        }
        Cmd::Sessions { state, json } => {
            let rows: Vec<serde_json::Value> = c
                .get(&format!("/sessions?state={}", state.unwrap_or_default()))
                .await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
                return Ok(());
            }
            println!("{} session(s)", rows.len());
            for r in rows {
                let pending: Vec<String> = r["actions"]
                    .as_object()
                    .map(|m| {
                        m.iter()
                            .filter(|(_, v)| v["status"] == "pending")
                            .map(|(k, _)| k.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                println!(
                    "{:<36} {:<7} {:<10} stops={:<3} prompts={:<3} {}  pending=[{}]",
                    r["id"].as_str().unwrap_or(""),
                    r["provider"].as_str().unwrap_or(""),
                    r["state"].as_str().unwrap_or(""),
                    r["stops"].as_array().map(|a| a.len()).unwrap_or(0),
                    r["user_prompts"],
                    r["name"].as_str().unwrap_or(""),
                    pending.join(",")
                );
            }
            Ok(())
        }
        Cmd::Session { id } => {
            let r: serde_json::Value = c.get(&format!("/sessions/{id}")).await?;
            println!("{}", serde_json::to_string_pretty(&r)?);
            Ok(())
        }
        Cmd::Ask { question, lines } => {
            let r: serde_json::Value = c
                .post(
                    "/ask",
                    &serde_json::json!({ "question": question.join(" "), "lines": lines }),
                )
                .await?;
            println!("{}", r["answer"].as_str().unwrap_or(""));
            Ok(())
        }
        Cmd::Send { pane, text, force } => {
            let r: serde_json::Value = c
                .post(
                    "/send",
                    &serde_json::json!({ "pane": pane, "text": text.join(" "), "force": force }),
                )
                .await?;
            if r["written"].as_bool() == Some(true) {
                println!("sent to {}", r["name"].as_str().unwrap_or(""));
            } else {
                println!(
                    "refused: {} is busy or you were just typing there (use --force to override)",
                    r["name"].as_str().unwrap_or("")
                );
            }
            Ok(())
        }
        Cmd::Nudge { pane, prompt } => {
            let r: serde_json::Value = c
                .post(
                    "/nudge",
                    &serde_json::json!({ "pane": pane, "prompt": prompt }),
                )
                .await?;
            println!(
                "{}",
                if r["written"].as_bool() == Some(true) {
                    "nudged"
                } else {
                    "refused: pane busy"
                }
            );
            Ok(())
        }
        Cmd::Close { pane } => {
            let r: serde_json::Value = c
                .post("/close", &serde_json::json!({ "pane": pane }))
                .await?;
            println!("closed {}", r["name"].as_str().unwrap_or(""));
            Ok(())
        }
        Cmd::Remind { text, in_, when } => {
            let secs = match in_ {
                Some(d) => Some(
                    humantime::parse_duration(&d)
                        .context("bad --in duration (try 30m, 2h)")?
                        .as_secs(),
                ),
                None => None,
            };
            let r: serde_json::Value = c.post("/remind", &serde_json::json!({ "text": text.join(" "), "due_in_secs": secs, "condition": when })).await?;
            println!("reminder #{} saved", r["id"]);
            Ok(())
        }
        Cmd::Reminders => {
            let r: Vec<serde_json::Value> = c.get("/reminders").await?;
            if r.is_empty() {
                println!("no pending reminders");
            }
            for x in r {
                println!(
                    "#{} {}  due={} when={}",
                    x["id"],
                    x["text"].as_str().unwrap_or(""),
                    x["due_at"].as_str().unwrap_or("-"),
                    x["condition"].as_str().unwrap_or("-")
                );
            }
            Ok(())
        }
        Cmd::Forget { id } => {
            let r: serde_json::Value = c.delete(&format!("/reminders/{id}")).await?;
            println!(
                "{}",
                if r["deleted"].as_bool() == Some(true) {
                    "deleted"
                } else {
                    "no such reminder"
                }
            );
            Ok(())
        }
        Cmd::Recover { target, yes } => {
            let r: serde_json::Value = c
                .post(
                    "/recover",
                    &serde_json::json!({ "target": target, "yes": yes }),
                )
                .await?;
            println!("{}", serde_json::to_string_pretty(&r)?);
            Ok(())
        }
        Cmd::Events { limit } => {
            let r: Vec<serde_json::Value> = c.get(&format!("/events?limit={limit}")).await?;
            for e in r {
                let pid = e["pane_id"].as_str().unwrap_or("-");
                println!(
                    "{}  {:<24} {:<8} {}",
                    e["at"].as_str().unwrap_or(""),
                    e["kind"].as_str().unwrap_or(""),
                    &pid[..8.min(pid.len())],
                    e["detail"]
                        .as_str()
                        .unwrap_or("")
                        .lines()
                        .next()
                        .unwrap_or("")
                );
            }
            Ok(())
        }
        Cmd::Notify { subject, body } => {
            let r: serde_json::Value = c
                .post(
                    "/notify",
                    &serde_json::json!({ "subject": subject, "body": body.join(" ") }),
                )
                .await?;
            println!("delivered via {}", r["channel"].as_str().unwrap_or("?"));
            Ok(())
        }
        Cmd::Daemon
        | Cmd::Config
        | Cmd::Install { .. }
        | Cmd::Hook { .. }
        | Cmd::Init
        | Cmd::Mcp
        | Cmd::Agent { .. }
        | Cmd::Ensure => unreachable!(),
    }
}

async fn daemon(cfg: Config) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_target(false)
        .init();
    let cfg = Arc::new(cfg);
    let store = Store::open(&Config::db_path())?;
    let iterm = Backend::from_env();
    let watcher = Watcher::new(cfg.clone(), iterm.clone(), store.clone())?;
    let contact = Contact::new(cfg.contact.clone(), store.clone());
    let brain = Brain::new(
        cfg.brain.clone(),
        cfg.prompts.get("orchestrator").unwrap_or("").to_string(),
    );
    store.event("daemon_start", None, env!("CARGO_PKG_VERSION"))?;

    // After a machine restart we asked for, bring every agent session back.
    if store.get_kv("pending_relaunch")?.is_some() {
        store.del_kv("pending_relaunch")?;
        if let Some(plan) = store.take_relaunch_plan()? {
            tracing::info!("replaying relaunch plan with {} sessions", plan.len());
            if !iterm.is_running().await {
                let _ = tokio::process::Command::new("open")
                    .args(["-a", "iTerm"])
                    .status()
                    .await;
                tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            }
            let report = recovery::replay_relaunch_plan(&iterm, &plan).await;
            recovery::log_restart("mac", "relaunch after reboot", &report);
            {
                let mut book = watcher.sessions.write().await;
                let now = chrono::Utc::now();
                for e in &plan {
                    if let Some(id) = &e.agent_session_id {
                        if let Some(r) = book.map.get_mut(id) {
                            r.note_restart(
                                "mac",
                                &format!("relaunched in {}", e.cwd.as_deref().unwrap_or("~")),
                                now,
                            );
                            let _ = book.save(id);
                        }
                    }
                }
            }
            for line in &report {
                tracing::info!("{line}");
            }
            let _ = contact
                .send_now("Sessions relaunched after restart", &report.join("\n"))
                .await;
        }
    }

    let engine = invariants::Engine::new(cfg.clone(), watcher.clone(), contact.clone());
    let app = server::App {
        cfg: cfg.clone(),
        watcher: watcher.clone(),
        brain,
        contact: contact.clone(),
    };

    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(watcher.clone().run());
    if cfg.invariants.docker_health {
        tasks.spawn(watcher.clone().docker_loop());
    }
    tasks.spawn(engine.run());
    tasks.spawn(reminders::run(watcher.clone(), contact.clone()));
    tasks.spawn(agent::schedule_loop(cfg.clone()));
    tasks.spawn(async move {
        if let Err(e) = server::serve(app).await {
            tracing::error!("server: {e:#}");
        }
    });
    while let Some(r) = tasks.join_next().await {
        if let Err(e) = r {
            tracing::error!("task ended: {e}");
        }
    }
    Ok(())
}
