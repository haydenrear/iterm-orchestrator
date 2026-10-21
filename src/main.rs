mod brain;
mod client;
mod config;
mod contact;
mod hooks;
mod install;
mod invariants;
mod iterm;
mod recovery;
mod reminders;
mod server;
mod snapshot;
mod state;
mod watcher;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::sync::Arc;

use crate::brain::Brain;
use crate::config::Config;
use crate::contact::Contact;
use crate::iterm::{AppleScriptIterm, Iterm};
use crate::state::Store;
use crate::watcher::Watcher;

#[derive(Parser)]
#[command(
    name = "orc",
    version,
    about = "Orchestrator over every iTerm2 agent terminal"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the orchestrator daemon (what launchd starts at login).
    Daemon,
    /// Show every pane, its state, open findings and pending reminders.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Ask the orchestrator a question about the terminals.
    Ask {
        question: Vec<String>,
        /// Screen lines per pane to include in the context.
        #[arg(long)]
        lines: Option<usize>,
    },
    /// Type a message into a pane (id prefix, name fragment, or 1-based index).
    Send {
        pane: String,
        text: Vec<String>,
        /// Type even if the agent is busy or the user was just active.
        #[arg(long)]
        force: bool,
    },
    /// Type an invariant's repair prompt into a pane (self_improvement | tickets_opened | bug_attribution).
    Nudge { pane: String, invariant: String },
    /// Close a pane (records its last message first).
    Close { pane: String },
    /// Leave a reminder with the orchestrator.
    Remind {
        text: Vec<String>,
        /// Fire after a duration, e.g. 30m, 2h.
        #[arg(long = "in")]
        in_: Option<String>,
        /// Fire when a condition holds: pane-idle:<pane>, session-complete:<pane>, pane-closed:<pane>, all-idle, docker-up.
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
    /// Write the hook relay script and launchd plist; optionally wire Claude Code hooks and load the agent.
    Install {
        /// Merge the hook into ~/.claude/settings.json (backs it up first).
        #[arg(long)]
        apply_hooks: bool,
        /// Register and start the launchd agent now.
        #[arg(long)]
        load: bool,
    },
    /// Print the config path and current config.
    Config,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = Config::load_or_init()?;
    match cli.cmd {
        Cmd::Daemon => daemon(cfg).await,
        Cmd::Config => {
            println!("# {}", Config::path().display());
            print!("{}", toml::to_string_pretty(&cfg)?);
            Ok(())
        }
        Cmd::Install { apply_hooks, load } => install::install(&cfg, apply_hooks, load),
        other => client_cmd(cfg, other).await,
    }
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
                println!(
                    "{:>2}. {:<8} {:<7} {:<17} {}  [{}]",
                    i + 1,
                    &p["id"].as_str().unwrap_or("")[..8.min(p["id"].as_str().unwrap_or("").len())],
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
        Cmd::Ask { question, lines } => {
            let q = question.join(" ");
            let r: serde_json::Value = c
                .post(
                    "/ask",
                    &serde_json::json!({ "question": q, "lines": lines }),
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
        Cmd::Nudge { pane, invariant } => {
            let r: serde_json::Value = c
                .post(
                    "/nudge",
                    &serde_json::json!({ "pane": pane, "invariant": invariant }),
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
                println!(
                    "{}  {:<22} {:<8} {}",
                    e["at"].as_str().unwrap_or(""),
                    e["kind"].as_str().unwrap_or(""),
                    &e["pane_id"].as_str().unwrap_or("-")
                        [..8.min(e["pane_id"].as_str().unwrap_or("-").len())],
                    e["detail"].as_str().unwrap_or("")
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
        Cmd::Daemon | Cmd::Config | Cmd::Install { .. } => unreachable!(),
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
    let iterm = AppleScriptIterm;
    let watcher = Watcher::new(cfg.clone(), iterm.clone(), store.clone());
    let contact = Contact::new(cfg.contact.clone(), store.clone());
    let brain = Brain::new(cfg.brain.clone(), cfg.prompts.system.clone());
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
    if cfg.brain.recommend_every_mins > 0 {
        tasks.spawn(recommend_loop(
            cfg.clone(),
            watcher.clone(),
            app.brain.clone(),
            contact.clone(),
        ));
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

/// Unsolicited recommendations: every N minutes, ask the brain what the user should do next
/// and send it only when it has something concrete to say.
async fn recommend_loop(
    cfg: Arc<Config>,
    watcher: Watcher<AppleScriptIterm>,
    brain: Brain,
    contact: Contact,
) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(
        cfg.brain.recommend_every_mins * 60,
    ));
    tick.tick().await;
    loop {
        tick.tick().await;
        let panes = watcher.panes().await;
        if panes.iter().all(|p| !p.provider.is_agent()) {
            continue;
        }
        let findings = invariants::describe_panes(&panes);
        let ctx = brain::context_pack(&panes, 40, &findings);
        let prompt = format!("{ctx}\n# Task\nIf, and only if, there is something the user should do now (a stuck pane, a question waiting, a finished session without follow-up), say it in at most three short lines. Otherwise reply exactly: NOTHING\n");
        match brain.think(&prompt).await {
            Ok(a) if a.trim() != "NOTHING" && !a.trim().is_empty() => {
                let _ = watcher.store.event("recommendation", None, &a);
                let _ = contact
                    .notify("recommendation", "Orchestrator recommendation", &a)
                    .await;
            }
            Ok(_) => {}
            Err(e) => tracing::warn!("recommend: {e:#}"),
        }
    }
}
