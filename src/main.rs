mod agenda;
mod agent;
mod brain;
mod client;
mod codex;
mod config;
mod contact;
mod disk;
mod github;
mod hooks;
mod install;
mod invariants;
mod iterm;
mod mcp;
mod project;
mod prs;
mod recovery;
mod reminders;
mod schedule;
mod selfimprove;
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
        /// The task for a one-shot run (default: the periodic_check prompt).
        #[arg(long)]
        task: Option<String>,
        /// Start a new agent session instead of resuming the persistent one.
        #[arg(long)]
        fresh: bool,
    },
    /// What the always-on agent has to look at: inactive sessions, harvests, pending actions, projects.
    Agenda {
        #[arg(long)]
        json: bool,
    },
    /// Projects (deduped by GitHub repository; worktrees and clones subsumed).
    Projects {
        #[arg(long)]
        json: bool,
    },
    /// Register, unregister or show a project.
    Project {
        #[command(subcommand)]
        cmd: ProjectCmd,
    },
    /// Answer "are you closing this session?": close (harvest findings first), close_skip, or keep.
    Decide {
        session: String,
        decision: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    /// Reopen an inactive session in a new iTerm tab (`--restarted`: every session a restart took).
    Reopen {
        session: Option<String>,
        #[arg(long)]
        restarted: bool,
    },
    /// A synopsis of what is happening across the terminals, from the agent.
    Synopsis,
    /// Run a schedule now (check, daily) in the daemon.
    Run { schedule: String },
    /// Take the live agent session over in an iTerm tab (or start one). Remote Control stays on.
    Attach,
    /// Check that everything the always-on agent needs is in place.
    Doctor,
    /// Disk usage and the largest agent leftovers (what the 3-hourly check recommends from).
    Disk,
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
    /// Print the config path and current config; `config set <dotted.key> <value>` changes one value
    /// (e.g. `config set agent.model claude-sonnet-5-5`; scheduled runs pick it up next run).
    Config {
        #[command(subcommand)]
        cmd: Option<ConfigCmd>,
    },
}

#[derive(Subcommand)]
enum ConfigCmd {
    Set { key: String, value: String },
}

#[derive(Subcommand)]
enum ProjectCmd {
    /// Register the project a directory belongs to (it gets the nightly review).
    Add { path: String },
    /// Stop the nightly review for a project (it stays tracked).
    Rm { project: String },
    /// One project with its sessions.
    Show { project: String },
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
            let out = if once || task.is_some() {
                let task = task.unwrap_or_else(|| {
                    config::render(
                        cfg.prompts.get("periodic_check").unwrap_or("Check."),
                        &[(
                            "now",
                            &chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
                        )],
                    )
                });
                agent::run_once(
                    &cfg,
                    &task,
                    cfg.agent.timeout_secs,
                    &agent::RunOpts {
                        label: "cli".into(),
                        ..Default::default()
                    },
                )
                .await?
            } else {
                agent::interactive(&cfg, fresh).await?
            };
            println!("{out}");
            Ok(())
        }
        Cmd::Synopsis => {
            let task = cfg
                .prompts
                .get("synopsis")
                .unwrap_or("Synopsis.")
                .to_string();
            println!(
                "{}",
                agent::run_once(
                    &cfg,
                    &task,
                    cfg.agent.timeout_secs,
                    &agent::RunOpts {
                        label: "synopsis".into(),
                        ..Default::default()
                    }
                )
                .await?
            );
            Ok(())
        }
        Cmd::Config { cmd: None } => {
            println!("# {}", Config::path().display());
            print!("{}", toml::to_string_pretty(&cfg)?);
            Ok(())
        }
        Cmd::Config {
            cmd: Some(ConfigCmd::Set { key, value }),
        } => {
            let path = Config::path();
            let mut doc: toml::Value = toml::from_str(&std::fs::read_to_string(&path)?)?;
            set_dotted(&mut doc, &key, &value)?;
            let text = toml::to_string_pretty(&doc)?;
            toml::from_str::<Config>(&text)
                .with_context(|| format!("{key} = {value} does not fit the config"))?;
            std::fs::write(&path, text)?;
            println!("{key} = {value}  ({})", path.display());
            Ok(())
        }
        Cmd::Doctor => doctor(&cfg).await,
        Cmd::Install { apply_hooks, load } => install::install(&cfg, apply_hooks, load),
        other => client_cmd(cfg, other).await,
    }
}

/// How long the relay waits for its stdin payload. Codex runs hooks from a long-lived app-server
/// that can hold stdin open, and kills the whole hook group at 2s (issue #20).
const HOOK_STDIN_BUDGET: std::time::Duration = std::time::Duration::from_millis(500);
/// Cap on the POST to the daemon. The event is best-effort; the agent must not wait on it.
const HOOK_HTTP_BUDGET: std::time::Duration = std::time::Duration::from_millis(300);

/// `iterm-orchestrator hook <provider>`: stdin payload -> daemon. Exit 0 whatever happens; agents must not block.
async fn hook_relay(provider: &str) -> Result<()> {
    let payload = hooks::read_payload(std::io::stdin(), HOOK_STDIN_BUDGET);
    if payload.trim().is_empty() {
        return Ok(());
    }
    let Ok(cfg) = Config::load_or_init() else {
        return Ok(());
    };
    let pane = std::env::var("ITERM_SESSION_ID").unwrap_or_default();
    // Which agent fired this, and is it the tab's own (its terminal's foreground job)? A child
    // `claude -p` inherits ITERM_SESSION_ID but not the terminal.
    let procs = hooks::ps_table();
    let agent = hooks::find_agent(std::process::id(), provider, |pid| procs.get(&pid).cloned())
        .map(|mut a| {
            a.multiplexed = std::env::var_os("TMUX").is_some() || std::env::var_os("STY").is_some();
            a
        });
    let body = serde_json::json!({ "provider": provider, "pane": pane, "agent": agent, "payload": serde_json::from_str::<serde_json::Value>(&payload).unwrap_or(serde_json::Value::String(payload)) });
    let Ok(http) = reqwest::Client::builder().timeout(HOOK_HTTP_BUDGET).build() else {
        return Ok(());
    };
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
        .stderr(err);
    agent::clean_claude_env_std(&mut cmd);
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
        Cmd::Agenda { json } => {
            let items: Vec<serde_json::Value> = c.get("/agenda").await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
                return Ok(());
            }
            if items.is_empty() {
                println!("nothing on the agenda");
            }
            for i in items {
                println!(
                    "[{}] {}\n    {}{}",
                    i["kind"].as_str().unwrap_or(""),
                    i["title"].as_str().unwrap_or(""),
                    i["detail"].as_str().unwrap_or(""),
                    i["session"]
                        .as_str()
                        .map(|s| format!("\n    session {s}"))
                        .unwrap_or_default()
                );
            }
            Ok(())
        }
        Cmd::Projects { json } => {
            let rows: Vec<serde_json::Value> = c.get("/projects").await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&rows)?);
                return Ok(());
            }
            println!("{} project(s)", rows.len());
            for r in rows {
                println!(
                    "{} {:<40} {:<28} sessions={} worktrees={} last_review={}",
                    if r["registered"].as_bool() == Some(true) {
                        "*"
                    } else {
                        " "
                    },
                    r["name"].as_str().unwrap_or(""),
                    r["key"].as_str().unwrap_or(""),
                    r["sessions"],
                    r["worktrees"].as_array().map(|a| a.len()).unwrap_or(0),
                    r["last_review_at"].as_str().unwrap_or("never")
                );
            }
            println!("(* registered: reviewed nightly)");
            Ok(())
        }
        Cmd::Project { cmd } => {
            let r: serde_json::Value = match cmd {
                ProjectCmd::Add { path } => {
                    let abs = std::fs::canonicalize(project::expand_tilde(&path))
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or(path);
                    c.post(
                        "/projects/register",
                        &serde_json::json!({ "project": abs, "registered": true }),
                    )
                    .await?
                }
                ProjectCmd::Rm { project } => {
                    c.post(
                        "/projects/register",
                        &serde_json::json!({ "project": project, "registered": false }),
                    )
                    .await?
                }
                ProjectCmd::Show { project } => {
                    c.get(&format!("/project?key={}", urlencode(&project)))
                        .await?
                }
            };
            println!("{}", serde_json::to_string_pretty(&r)?);
            Ok(())
        }
        Cmd::Decide {
            session,
            decision,
            note,
        } => {
            let r: serde_json::Value = c
                .post(
                    &format!("/sessions/{}/decision", urlencode(&session)),
                    &serde_json::json!({ "decision": decision, "note": note }),
                )
                .await?;
            println!(
                "{} -> {} ({})",
                r["session"].as_str().unwrap_or(""),
                r["decision"].as_str().unwrap_or(""),
                r["state"].as_str().unwrap_or("")
            );
            Ok(())
        }
        Cmd::Reopen { session, restarted } => {
            let ids: Vec<String> = match (session, restarted) {
                (Some(s), _) => vec![s],
                (None, true) => {
                    let items: Vec<serde_json::Value> = c.get("/agenda").await?;
                    items
                        .iter()
                        .filter(|i| {
                            i["kind"] == "inactive_session"
                                && i["detail"].as_str().unwrap_or("").contains("restart")
                        })
                        .filter_map(|i| i["session"].as_str().map(String::from))
                        .collect()
                }
                (None, false) => anyhow::bail!("name a session, or pass --restarted"),
            };
            if ids.is_empty() {
                println!("nothing to reopen");
            }
            for id in ids {
                match c
                    .post::<serde_json::Value>(
                        &format!("/sessions/{}/reopen", urlencode(&id)),
                        &serde_json::json!({}),
                    )
                    .await
                {
                    Ok(r) => println!(
                        "reopened {} in {}: {}",
                        id,
                        r["cwd"].as_str().unwrap_or(""),
                        r["command"].as_str().unwrap_or("")
                    ),
                    Err(e) => println!("FAILED {id}: {e:#}"),
                }
            }
            Ok(())
        }
        Cmd::Attach => {
            let r: serde_json::Value = c.post("/agent/attach", &serde_json::json!({})).await?;
            match r["resumed"].as_str() {
                Some(name) => println!("took over \"{name}\" in a new iTerm tab"),
                None => println!("started an agent session in a new iTerm tab"),
            }
            Ok(())
        }
        Cmd::Disk => {
            let r: serde_json::Value = c.get("/disk").await?;
            for v in r["volumes"].as_array().cloned().unwrap_or_default() {
                println!(
                    "{:<24} {:>3}% used, {} free",
                    v["mount"].as_str().unwrap_or(""),
                    v["used_pct"],
                    human(v["available"].as_u64().unwrap_or(0))
                );
            }
            println!();
            for i in r["largest"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .take(25)
            {
                println!(
                    "{:>9}  {:<15} {}  {}",
                    human(i["bytes"].as_u64().unwrap_or(0)),
                    i["kind"].as_str().unwrap_or(""),
                    i["path"].as_str().unwrap_or(""),
                    i["note"].as_str().unwrap_or("")
                );
            }
            println!("\n{}", r["docker_system_df"].as_str().unwrap_or(""));
            Ok(())
        }
        Cmd::Run { schedule } => {
            let r: serde_json::Value = c
                .post(
                    &format!("/schedules/{}/run", urlencode(&schedule)),
                    &serde_json::json!({}),
                )
                .await?;
            println!("{}", r["status"].as_str().unwrap_or("started"));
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
        | Cmd::Config { .. }
        | Cmd::Doctor
        | Cmd::Install { .. }
        | Cmd::Hook { .. }
        | Cmd::Init
        | Cmd::Mcp
        | Cmd::Agent { .. }
        | Cmd::Synopsis
        | Cmd::Ensure => unreachable!(),
    }
}

fn human(b: u64) -> String {
    let units = ["B", "K", "M", "G", "T"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1}{}", units[i])
}

/// Set `a.b.c = value` in a TOML document; the value is parsed as TOML, else taken as a string.
fn set_dotted(doc: &mut toml::Value, key: &str, value: &str) -> Result<()> {
    let parsed: toml::Value = toml::from_str::<toml::Table>(&format!("v = {value}"))
        .ok()
        .and_then(|mut t| t.remove("v"))
        .unwrap_or_else(|| toml::Value::String(value.to_string()));
    let mut cur = doc;
    let parts: Vec<&str> = key.split('.').collect();
    for (i, p) in parts.iter().enumerate() {
        let table = cur
            .as_table_mut()
            .ok_or_else(|| anyhow::anyhow!("{key}: {p} is not a table"))?;
        if i == parts.len() - 1 {
            table.insert(p.to_string(), parsed);
            return Ok(());
        }
        cur = table
            .entry(p.to_string())
            .or_insert_with(|| toml::Value::Table(Default::default()));
    }
    Ok(())
}

/// Everything the always-on agent needs, checked from the outside.
async fn doctor(cfg: &Config) -> Result<()> {
    let ok = |b: bool| if b { "ok  " } else { "FAIL" };
    let c = client::Client::new(cfg);
    let status: Option<serde_json::Value> = c.get("/status").await.ok();
    println!(
        "{} daemon answering on {}",
        ok(status.is_some()),
        cfg.base_url()
    );
    let uid = unsafe { install::getuid() };
    let loaded = std::process::Command::new("launchctl")
        .args(["print", &format!("gui/{uid}/{}", install::LAUNCHD_LABEL)])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    println!(
        "{} launchd agent {} (starts at login)",
        ok(loaded),
        install::LAUNCHD_LABEL
    );
    let panes = status
        .as_ref()
        .and_then(|s| s["panes"].as_array().map(|a| a.len()))
        .unwrap_or(0);
    println!(
        "{} iTerm2 automation: the daemon sees {panes} pane(s){}",
        ok(panes > 0),
        if panes == 0 {
            " (allow the daemon under System Settings > Privacy & Security > Automation)"
        } else {
            ""
        }
    );
    let plist = std::fs::read_to_string(
        dirs::home_dir()
            .unwrap()
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", install::LAUNCHD_LABEL)),
    )
    .unwrap_or_default();
    let path = plist
        .split("<key>PATH</key><string>")
        .nth(1)
        .and_then(|r| r.split("</string>").next())
        .unwrap_or("")
        .to_string();
    for bin in ["claude", "codex", "gh", "git", "iterm-orchestrator-contact"] {
        let found = path
            .split(':')
            .any(|d| std::path::Path::new(d).join(bin).exists());
        println!("{} {bin} on the daemon's PATH", ok(found));
    }
    let gh = std::process::Command::new("gh")
        .args(["auth", "status"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    println!("{} gh logged in (PRs, issues, agent labels)", ok(gh));
    let events: Vec<serde_json::Value> = c.get("/events?limit=500").await.unwrap_or_default();
    let count = |k: &str| {
        events
            .iter()
            .filter(|e| {
                e["kind"]
                    .as_str()
                    .map(|x| x.starts_with(k))
                    .unwrap_or(false)
            })
            .count()
    };
    println!(
        "{} Claude Code hooks: {} hook event(s) recently{}",
        ok(count("hook:") > 0),
        count("hook:"),
        if count("hook:") == 0 {
            " (restart open Claude sessions to load the plugin)"
        } else {
            ""
        }
    );
    let db = codex::state_db(&codex::codex_home());
    println!(
        "{} Codex thread index {}; {} tab(s) bound",
        ok(db.is_some()),
        db.map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found (falls back to scanning rollouts)".into()),
        count("codex_bound")
    );
    let homes = codex::codex_homes(&codex::tracked_dirs());
    if homes.len() > 1 {
        println!(
            "{} {} more Codex home(s) (read on demand; live only under an open Codex tab): {}",
            ok(true),
            homes.len() - 1,
            homes[1..]
                .iter()
                .map(|h| h.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let trusted = std::fs::read_to_string(dirs::home_dir().unwrap().join(".claude.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v["projects"][config::home_dir().to_string_lossy().as_ref()]["hasTrustDialogAccepted"]
                .as_bool()
        })
        .unwrap_or(false)
        || interactive_transcript_exists(&config::home_dir());
    println!(
        "{} agent folder trusted by Claude Code{}",
        ok(trusted),
        if trusted {
            ""
        } else {
            " (run `iterm-orchestrator attach` once and accept the prompt; hidden Remote Control sessions cannot)"
        }
    );
    let pending: Vec<String> = [config::home_dir(), config::Config::prompts_dir()]
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".md.new"))
        .map(|p| p.display().to_string())
        .collect();
    println!(
        "{} shipped prompts current{}",
        ok(pending.is_empty()),
        if pending.is_empty() {
            String::new()
        } else {
            format!(
                " (edited locally; merge the new version: {})",
                pending.join(", ")
            )
        }
    );
    println!(
        "     agent: provider {} model {} mode {} permission-mode {} effort {}; {} runs/day max",
        cfg.agent.provider,
        cfg.agent.model.as_deref().unwrap_or("(default)"),
        cfg.agent.mode,
        cfg.agent.permission_mode,
        cfg.agent.effort,
        cfg.agent.max_runs_per_day
    );
    for s in &cfg.schedules {
        println!(
            "     schedule {}: {} -> prompts/{}.md{}",
            s.name,
            s.every
                .as_deref()
                .map(|e| format!("every {e}"))
                .or(s.at.as_deref().map(|a| format!("daily at {a}")))
                .unwrap_or_default(),
            s.prompt,
            s.model
                .as_deref()
                .map(|m| format!(" (model {m})"))
                .unwrap_or_default()
        );
    }
    let live: serde_json::Value = c.get("/agent/live").await.unwrap_or_default();
    match live["live"]["name"].as_str() {
        Some(n) => println!("ok   live agent session: \"{n}\" (continue it in the Claude app, or `iterm-orchestrator attach`)"),
        None => println!("     no live agent session"),
    }
    let denials = count("agent_permission_denied");
    println!(
        "{} agent permission denials recently: {denials}{}",
        ok(denials == 0),
        if denials > 0 {
            " (see `iterm-orchestrator events`)"
        } else {
            ""
        }
    );
    let contact = config::home_dir().join("contact.toml").exists();
    let gmail = std::process::Command::new("security")
        .args([
            "find-generic-password",
            "-a",
            "gmail",
            "-s",
            "iterm-orchestrator-contact",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    println!(
        "{} contact: contact.toml {} · Gmail app password in keychain {}",
        ok(contact && gmail),
        if contact { "present" } else { "missing" },
        if gmail { "present" } else { "missing" }
    );
    Ok(())
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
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
    tasks.spawn(schedule::run(cfg.clone(), watcher.clone()));
    tasks.spawn(prs::run(watcher.clone()));
    {
        let book = watcher.projects.read().await;
        for p in book.map.values().filter(|p| p.registered) {
            let _ = selfimprove::ensure_project(&Config::self_improvement_dir(), p);
        }
    }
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

/// Newer Claude Code versions no longer set `hasTrustDialogAccepted`; an interactive (non `-p`)
/// session that saved a transcript in the folder could only have started past the trust prompt.
fn interactive_transcript_exists(dir: &std::path::Path) -> bool {
    let slug = project::claude_slug(&dir.to_string_lossy());
    std::fs::read_dir(project::claude_projects_dir().join(slug))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .any(|e| {
            std::fs::read_to_string(e.path())
                .map(|t| {
                    t.lines()
                        .take(50)
                        .any(|l| l.contains(r#""entrypoint":"cli""#))
                })
                .unwrap_or(false)
        })
}
