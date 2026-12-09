//! The always-on agent's clock. `[[schedule]]` entries in config.toml: by default `check` (every
//! 3 hours: `prompts/periodic_check.md`) and `daily` (21:00 local: `prompts/daily_rundown.md`,
//! which also reviews each registered project; it restarts the `check` clock). One agent session
//! per run: with `agent.mode = "remote"` it is a Remote Control session the user can continue
//! from the Claude app, replaced by the next run. `agent.max_runs_per_day` caps the sessions.
//! The last start of each schedule is kept in the ledger's kv table, so a restart neither repeats
//! nor skips a run; daily runs never catch up a prior day’s slot. `self-improvement/` is
//! committed after each run and whenever it has been quiet for two minutes.

use anyhow::{anyhow, Result};
use chrono::{DateTime, Duration, Local, NaiveTime, TimeZone, Utc};
use std::sync::Arc;

use crate::agent::{log_run, run_once, RunOpts};
use crate::config::{render, Config, ScheduleSpec};
use crate::iterm::Iterm;
use crate::project::{project_transcripts, safe_name};
use crate::watcher::Watcher;

/// The most recent daily slot at or before `now`.
pub fn last_slot(at: NaiveTime, now: DateTime<Local>) -> DateTime<Local> {
    let today = now.date_naive().and_time(at);
    let today = Local.from_local_datetime(&today).earliest().unwrap_or(now);
    if today <= now {
        today
    } else {
        today - Duration::days(1)
    }
}

/// Whether `spec` should start now, given when it last started.
pub fn due(
    spec: &ScheduleSpec,
    last: Option<DateTime<Local>>,
    now: DateTime<Local>,
) -> Result<bool> {
    if !spec.enabled {
        return Ok(false);
    }
    if let Some(every) = &spec.every {
        let d = humantime::parse_duration(every)
            .map_err(|e| anyhow!("schedule {}: bad every {every:?}: {e}", spec.name))?;
        let d = Duration::from_std(d)?;
        return Ok(last.map(|l| now - l >= d).unwrap_or(true));
    }
    if let Some(at) = &spec.at {
        let t = NaiveTime::parse_from_str(at, "%H:%M")
            .map_err(|e| anyhow!("schedule {}: bad at {at:?} (HH:MM): {e}", spec.name))?;
        let slot = last_slot(t, now);
        if slot.date_naive() != now.date_naive() {
            return Ok(false);
        }
        return Ok(match last {
            Some(l) => l < slot,
            // Never ran: only tonight's slot counts, so a fresh install at noon waits for 21:00.
            None => slot.date_naive() == now.date_naive(),
        });
    }
    Err(anyhow!("schedule {} needs `every` or `at`", spec.name))
}

fn kv_key(name: &str) -> String {
    format!("schedule:{name}")
}

/// Scheduled sessions started since local midnight.
fn runs_today(store: &crate::state::Store) -> usize {
    let midnight = Local::now().date_naive().and_hms_opt(0, 0, 0).unwrap();
    store
        .recent_events(500)
        .map(|v| {
            v.iter()
                .filter(|e| e.kind == "schedule_start")
                .filter(|e| e.at.with_timezone(&Local).naive_local() >= midnight)
                .count()
        })
        .unwrap_or(0)
}

/// Commit self-improvement/ when nothing in it changed for two minutes (covers sessions the user
/// continues from the Claude app long after the scheduled run returned).
fn commit_if_quiet(cfg: &Config) {
    let dir = Config::self_improvement_dir();
    let newest = newest_mtime(&dir);
    if newest
        .map(|t| t.elapsed().map(|e| e.as_secs() >= 120).unwrap_or(false))
        .unwrap_or(false)
    {
        commit(
            cfg,
            &format!("agent notes {}", Local::now().format("%Y-%m-%d %H:%M")),
        );
    }
}

fn newest_mtime(dir: &std::path::Path) -> Option<std::time::SystemTime> {
    let mut newest = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).ok()?.flatten() {
            let p = e.path();
            if p.file_name().map(|n| n == ".git").unwrap_or(false) {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(m) = e.metadata().and_then(|m| m.modified()) {
                if newest.map(|n| m > n).unwrap_or(true) {
                    newest = Some(m);
                }
            }
        }
    }
    newest
}

pub async fn run<I: Iterm + Clone + 'static>(cfg: Arc<Config>, watcher: Watcher<I>) {
    let specs: Vec<ScheduleSpec> = cfg
        .schedules
        .iter()
        .filter(|s| s.enabled)
        .cloned()
        .collect();
    for s in &specs {
        if let Err(e) = due(s, None, Local::now()) {
            tracing::error!("{e:#}");
        }
    }
    // Schedules are minute-grained; a 30 s tick is enough and keeps the loop quiet (issue #39).
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_commit_check = std::time::Instant::now();
    let mut last_tab_check = None;
    loop {
        tick.tick().await;
        if last_tab_check
            .map(|t: std::time::Instant| t.elapsed().as_secs() >= 60)
            .unwrap_or(true)
        {
            last_tab_check = Some(std::time::Instant::now());
            if let Err(e) = crate::agent::ensure_remote_tab(&cfg, &watcher.iterm).await {
                tracing::warn!("restore orchestrator tab: {e:#}");
            }
        }
        if last_commit_check.elapsed().as_secs() >= 60 {
            last_commit_check = std::time::Instant::now();
            commit_if_quiet(&cfg);
        }
        for spec in &specs {
            let last = watcher
                .store
                .get_kv(&kv_key(&spec.name))
                .ok()
                .flatten()
                .and_then(|v| DateTime::parse_from_rfc3339(&v).ok())
                .map(|t| t.with_timezone(&Local));
            let now = Local::now();
            if !due(spec, last, now).unwrap_or(false) {
                continue;
            }
            // Record the start first: a crash mid-run must not cause a retry storm.
            let _ = watcher.store.set_kv(&kv_key(&spec.name), &now.to_rfc3339());
            for r in &spec.resets {
                let _ = watcher.store.set_kv(&kv_key(r), &now.to_rfc3339());
            }
            let today = runs_today(&watcher.store);
            if today >= cfg.agent.max_runs_per_day as usize {
                let _ = watcher.store.event(
                    "schedule_skipped",
                    None,
                    &format!("{}: {today} runs today (agent.max_runs_per_day)", spec.name),
                );
                continue;
            }
            run_schedule(&cfg, &watcher, spec).await;
        }
    }
}

/// One scheduled run, start to commit.
pub async fn run_schedule<I: Iterm + Clone + 'static>(
    cfg: &Config,
    watcher: &Watcher<I>,
    spec: &ScheduleSpec,
) {
    let prompts = Config::load_prompts().unwrap_or_default();
    let now = Local::now();
    let date = now.format("%Y-%m-%d").to_string();
    let _ = watcher.store.event("schedule_start", None, &spec.name);
    let mut summaries = Vec::new();
    if let Some(pp) = &spec.per_project_prompt {
        let template = prompts.get(pp).unwrap_or("").to_string();
        for (key, answer) in project_reviews(cfg, watcher, &template, &date, spec).await {
            summaries.push(format!("### {key}\n{answer}"));
        }
    }
    let task = render(
        prompts.get(&spec.prompt).unwrap_or("Scheduled run."),
        &[
            ("now", &now.format("%Y-%m-%d %H:%M").to_string()),
            ("date", &date),
            (
                "project_summaries",
                &if summaries.is_empty() {
                    "No per-project review runs (see the project list below).".to_string()
                } else {
                    summaries.join("\n\n")
                },
            ),
            ("projects_due", &projects_due(watcher).await),
        ],
    );
    let opts = RunOpts {
        label: spec.name.clone(),
        model: spec.model.clone(),
        ..Default::default()
    };
    let r = if cfg.agent.mode == "remote" && cfg.agent.provider == "claude" {
        crate::agent::run_remote(cfg, &watcher.iterm, &task, spec.timeout_secs, &opts).await
    } else {
        run_once(cfg, &task, spec.timeout_secs, &opts).await
    };
    if let Err(e) = &r {
        let _ = crate::contact::Contact::new(cfg.contact.clone(), watcher.store.clone())
            .notify(
                &format!("schedule-failed:{}", spec.name),
                &format!("iterm-orchestrator {} run failed", spec.name),
                &format!("{e:#}"),
            )
            .await;
    }
    log_run(&format!("schedule:{}", spec.name), &spec.prompt, &r);
    commit(
        cfg,
        &format!("{} {}", spec.name, now.format("%Y-%m-%d %H:%M")),
    );
}

fn commit(cfg: &Config, message: &str) {
    if let Some(id) = crate::selfimprove::commit(
        &Config::self_improvement_dir(),
        message,
        cfg.self_improvement.remote.as_deref(),
    ) {
        tracing::info!("self-improvement committed {id}: {message}");
    }
}

/// The registered projects with activity since their last review, as prompt lines.
async fn projects_due<I: Iterm + Clone + 'static>(watcher: &Watcher<I>) -> String {
    let book = watcher.projects.read().await;
    let lines: Vec<String> = book
        .sorted()
        .into_iter()
        .filter(|p| p.registered)
        .map(|p| {
            format!(
                "- {} (key {}, notes self-improvement/projects/{}/, last review {})",
                p.name,
                p.key,
                p.si_dir(),
                p.self_improvement
                    .last_review_at
                    .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string())
                    .unwrap_or_else(|| "never".into())
            )
        })
        .collect();
    if lines.is_empty() {
        "(no registered projects)".into()
    } else {
        lines.join("\n")
    }
}

/// Registered projects with sessions or transcripts since their last review, newest first,
/// each reviewed by a fresh agent. Marks `last_review_at` on success.
async fn project_reviews<I: Iterm + Clone + 'static>(
    cfg: &Config,
    watcher: &Watcher<I>,
    template: &str,
    date: &str,
    spec: &ScheduleSpec,
) -> Vec<(String, String)> {
    let due: Vec<_> = {
        let book = watcher.projects.read().await;
        let sessions = watcher.sessions.read().await;
        let mut v: Vec<_> = book
            .sorted()
            .into_iter()
            .filter(|p| p.registered)
            .filter(|p| {
                let since = p.self_improvement.last_review_at;
                let live = sessions.map.values().any(|r| {
                    r.project.as_deref() == Some(p.key.as_str())
                        && since.map(|t| r.last_seen > t).unwrap_or(true)
                });
                live || !project_transcripts(
                    p,
                    Some(since.unwrap_or_else(|| Utc::now() - Duration::days(7))),
                )
                .is_empty()
            })
            .cloned()
            .collect();
        v.truncate(cfg.self_improvement.max_projects_per_night);
        v
    };
    let mut out = Vec::new();
    for p in due {
        let since = p
            .self_improvement
            .last_review_at
            .unwrap_or_else(|| Utc::now() - Duration::days(7));
        let paths: Vec<String> = p
            .paths()
            .into_iter()
            .filter(|x| std::path::Path::new(x).is_dir())
            .collect();
        let task = render(
            template,
            &[
                ("project", &p.key),
                ("name", &p.name),
                ("safe_key", &safe_name(&p.key)),
                ("wiki_dir", &p.si_dir()),
                ("date", date),
                ("since", &since.format("%Y-%m-%d %H:%M UTC").to_string()),
                ("paths", &paths.join(", ")),
            ],
        );
        let opts = RunOpts {
            add_dirs: paths,
            label: format!("project_review:{}", p.key),
            model: spec.model.clone(),
        };
        let r = run_once(cfg, &task, spec.timeout_secs, &opts).await;
        log_run(&format!("project_review:{}", p.key), &p.key, &r);
        match r {
            Ok(answer) => {
                let mut book = watcher.projects.write().await;
                if let Some(rec) = book.map.get_mut(&p.key) {
                    rec.self_improvement.last_review_at = Some(Utc::now());
                    rec.self_improvement.last_review_note =
                        answer.lines().take(3).collect::<Vec<_>>().join(" / ");
                    let _ = book.save(&p.key);
                }
                out.push((p.name.clone(), answer));
            }
            Err(e) => out.push((p.name.clone(), format!("review failed: {e:#}"))),
        }
        commit(cfg, &format!("project review {} {date}", p.name));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(y: i32, m: u32, d: u32, h: u32, min: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap()
    }

    fn daily() -> ScheduleSpec {
        ScheduleSpec {
            name: "daily".into(),
            at: Some("21:00".into()),
            prompt: "p".into(),
            ..Default::default()
        }
    }

    #[test]
    fn check_runs_first_then_every_three_hours() {
        let s = ScheduleSpec {
            name: "check".into(),
            every: Some("3h".into()),
            prompt: "p".into(),
            ..Default::default()
        };
        let now = local(2026, 10, 24, 10, 0);
        assert!(due(&s, None, now).unwrap());
        assert!(!due(&s, Some(now - Duration::minutes(179)), now).unwrap());
        assert!(due(&s, Some(now - Duration::minutes(180)), now).unwrap());
    }

    #[test]
    fn daily_waits_for_tonight_and_never_catches_up_in_the_morning() {
        let s = daily();
        // fresh install at noon: wait for 21:00
        assert!(!due(&s, None, local(2026, 10, 24, 12, 0)).unwrap());
        assert!(due(&s, None, local(2026, 10, 24, 21, 0)).unwrap());
        // ran at 21:00: not again tonight, nor next morning
        let ran = local(2026, 10, 24, 21, 0);
        assert!(!due(&s, Some(ran), local(2026, 10, 24, 23, 0)).unwrap());
        assert!(!due(&s, Some(ran), local(2026, 10, 25, 8, 0)).unwrap());
        assert!(due(&s, Some(ran), local(2026, 10, 25, 21, 1)).unwrap());
        // asleep through last night's slot: wait for tonight
        let before = local(2026, 10, 24, 20, 0);
        assert!(!due(&s, Some(before), local(2026, 10, 25, 7, 30)).unwrap());
        assert!(!due(&s, Some(before), local(2026, 10, 25, 9, 0)).unwrap());
        assert!(due(&s, Some(before), local(2026, 10, 25, 21, 0)).unwrap());
        assert!(!due(
            &s,
            Some(local(2026, 10, 25, 7, 30)),
            local(2026, 10, 25, 9, 0)
        )
        .unwrap());
    }

    #[test]
    fn bad_specs_are_errors() {
        let mut s = daily();
        s.at = Some("9pm".into());
        assert!(due(&s, None, Local::now()).is_err());
        s.at = None;
        assert!(due(&s, None, Local::now()).is_err());
        s.enabled = false;
        assert!(!due(&s, None, Local::now()).unwrap());
    }
}
