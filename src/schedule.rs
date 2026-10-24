//! The always-on agent's clock. `[[schedule]]` entries in config.toml: by default `hourly`
//! (every hour: `prompts/hourly_check.md`) and `daily` (21:00 local: one fresh
//! `prompts/project_review.md` run per registered project with activity since its last review,
//! then `prompts/daily_rundown.md`). The last start of each schedule is kept in the ledger's kv
//! table, so a restart neither repeats nor skips a run; a daily slot missed while the Mac slept
//! runs on wake. After every run the daemon commits `self-improvement/`.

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

pub async fn run<I: Iterm + Clone + 'static>(cfg: Arc<Config>, watcher: Watcher<I>) {
    let specs: Vec<ScheduleSpec> = cfg
        .schedules
        .iter()
        .filter(|s| s.enabled)
        .cloned()
        .collect();
    if specs.is_empty() {
        return;
    }
    for s in &specs {
        if let Err(e) = due(s, None, Local::now()) {
            tracing::error!("{e:#}");
        }
    }
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(5));
    loop {
        tick.tick().await;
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
        for (key, answer) in project_reviews(cfg, watcher, &template, &date).await {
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
                    "No registered project had activity since its last review.".to_string()
                } else {
                    summaries.join("\n\n")
                },
            ),
        ],
    );
    let opts = RunOpts {
        label: spec.name.clone(),
        ..Default::default()
    };
    let r = run_once(cfg, &task, spec.timeout_secs, &opts).await;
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

/// Registered projects with sessions or transcripts since their last review, newest first,
/// each reviewed by a fresh agent. Marks `last_review_at` on success.
async fn project_reviews<I: Iterm + Clone + 'static>(
    cfg: &Config,
    watcher: &Watcher<I>,
    template: &str,
    date: &str,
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
                ("date", date),
                ("since", &since.format("%Y-%m-%d %H:%M UTC").to_string()),
                ("paths", &paths.join(", ")),
            ],
        );
        let opts = RunOpts {
            add_dirs: paths,
            label: format!("project_review:{}", p.key),
        };
        let r = run_once(
            cfg,
            &task,
            cfg.schedules
                .iter()
                .find(|s| s.per_project_prompt.is_some())
                .map(|s| s.timeout_secs)
                .unwrap_or(1800),
            &opts,
        )
        .await;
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
    fn hourly_runs_first_then_every_hour() {
        let s = ScheduleSpec {
            name: "hourly".into(),
            every: Some("1h".into()),
            prompt: "p".into(),
            ..Default::default()
        };
        let now = local(2026, 10, 24, 10, 0);
        assert!(due(&s, None, now).unwrap());
        assert!(!due(&s, Some(now - Duration::minutes(59)), now).unwrap());
        assert!(due(&s, Some(now - Duration::minutes(60)), now).unwrap());
    }

    #[test]
    fn daily_waits_for_its_slot_and_catches_up_once() {
        let s = daily();
        // fresh install at noon: wait for 21:00
        assert!(!due(&s, None, local(2026, 10, 24, 12, 0)).unwrap());
        assert!(due(&s, None, local(2026, 10, 24, 21, 0)).unwrap());
        // ran at 21:00: not again tonight, nor next morning
        let ran = local(2026, 10, 24, 21, 0);
        assert!(!due(&s, Some(ran), local(2026, 10, 24, 23, 0)).unwrap());
        assert!(!due(&s, Some(ran), local(2026, 10, 25, 8, 0)).unwrap());
        assert!(due(&s, Some(ran), local(2026, 10, 25, 21, 1)).unwrap());
        // asleep through last night's slot: runs on wake, once
        let before = local(2026, 10, 24, 20, 0);
        assert!(due(&s, Some(before), local(2026, 10, 25, 7, 30)).unwrap());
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
