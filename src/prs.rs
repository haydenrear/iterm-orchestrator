//! Agent PRs: every pull request an agent session opened is labelled `agent` on GitHub, so the
//! user, the orchestrator agent and `list_prs` can tell them from the user's own (agents push with
//! the user's `gh` login). Detection reads transcripts, Claude Code and Codex alike: a PR URL that
//! follows a `gh pr create` (or a create-pull-request tool call) within a few lines. Every ten
//! minutes the daemon scans the new bytes of each tracked project's recent transcripts, labels
//! what it finds, and records it on the project (`agent_prs`).

use anyhow::{anyhow, Result};
use chrono::{Duration, Utc};
use regex::Regex;
use std::collections::HashMap;
use std::process::Stdio;
use tokio::process::Command;

use crate::project::{AgentPr, ProjectRecord};

pub const LABEL: &str = "agent";

/// PRs created in `text`: (owner, repo, number, url). A URL counts only within a few lines after a
/// creation command, so a PR merely mentioned or reviewed is not claimed.
pub fn detect(text: &str) -> Vec<(String, String, u64, String)> {
    let url =
        Regex::new(r"https://github\.com/([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+)/pull/(\d+)").unwrap();
    let mut out: Vec<(String, String, u64, String)> = Vec::new();
    let mut armed = 0usize;
    for line in text.lines() {
        let creates = line.contains("gh pr create")
            || line.contains("create_pull_request")
            || line.contains("pulls.create");
        if creates {
            armed = 6;
        }
        if armed > 0 {
            // The first PR URL after the creation command is its output; later ones are mentions.
            let hit = url
                .captures_iter(line)
                .find(|c| !(creates && line_mentions_only(line, &c[0])));
            if let Some(c) = hit {
                let n: u64 = c[3].parse().unwrap_or(0);
                let item = (
                    c[1].to_string(),
                    c[2].trim_end_matches(".git").to_string(),
                    n,
                    c[0].to_string(),
                );
                if n > 0 && !out.contains(&item) {
                    out.push(item);
                }
                armed = 0;
                continue;
            }
            if !creates {
                armed -= 1;
            }
        }
    }
    out
}

/// The creation command line itself names a URL only as an argument (`--body "see …/pull/3"`);
/// the PR it creates appears in the result that follows.
fn line_mentions_only(line: &str, url: &str) -> bool {
    line.find("gh pr create")
        .map(|i| line.find(url).map(|u| u > i).unwrap_or(false))
        .unwrap_or(false)
        && !line.contains("tool_result")
        && !line.contains("output")
}

async fn gh(args: &[&str]) -> Result<String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        Command::new("gh").args(args).stdin(Stdio::null()).output(),
    )
    .await
    .map_err(|_| anyhow!("gh timed out"))??;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(anyhow!("{}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// Add the `agent` label, creating it in the repository first if it does not exist.
pub async fn label(slug: &str, number: u64) -> Result<()> {
    let n = number.to_string();
    match gh(&["pr", "edit", &n, "-R", slug, "--add-label", LABEL]).await {
        Ok(_) => Ok(()),
        Err(e)
            if e.to_string().to_lowercase().contains("not found")
                || e.to_string().contains("label") =>
        {
            let _ = gh(&[
                "label",
                "create",
                LABEL,
                "-R",
                slug,
                "--color",
                "5319E7",
                "--description",
                "Opened by a coding agent (iterm-orchestrator)",
            ])
            .await;
            gh(&["pr", "edit", &n, "-R", slug, "--add-label", LABEL])
                .await
                .map(|_| ())
        }
        Err(e) => Err(e),
    }
}

/// Read offsets per transcript, so each scan reads only what was appended.
#[derive(Default)]
pub struct Scanner {
    offsets: HashMap<String, u64>,
}

impl Scanner {
    /// New agent PRs in this project's transcripts since the last scan (first scan: last 7 days).
    pub fn scan(&mut self, p: &ProjectRecord) -> Vec<AgentPr> {
        let Some(slug) = p.github.as_ref().map(|g| g.slug().to_lowercase()) else {
            return vec![];
        };
        let known: Vec<u64> = p.agent_prs.iter().map(|a| a.number).collect();
        let mut found = Vec::new();
        for t in crate::project::project_transcripts(p, Some(Utc::now() - Duration::days(7))) {
            let start = self
                .offsets
                .get(&t.path)
                .copied()
                .unwrap_or(t.bytes.saturating_sub(16 << 20));
            if start >= t.bytes {
                self.offsets.insert(t.path.clone(), t.bytes);
                continue;
            }
            let text = read_range(&t.path, start, t.bytes);
            self.offsets.insert(t.path.clone(), t.bytes);
            for (owner, repo, number, url) in detect(&text) {
                if format!("{owner}/{repo}").to_lowercase() != slug
                    || known.contains(&number)
                    || found.iter().any(|f: &AgentPr| f.number == number)
                {
                    continue;
                }
                found.push(AgentPr {
                    number,
                    url,
                    session: t.session_id.clone(),
                    provider: t.provider.clone(),
                    at: Utc::now(),
                    labeled: false,
                });
            }
        }
        found
    }
}

fn read_range(path: &str, start: u64, end: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut f) = std::fs::File::open(path) else {
        return String::new();
    };
    if f.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buf = vec![0u8; (end - start) as usize];
    let n = f.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    String::from_utf8_lossy(&buf).into_owned()
}

/// The daemon loop: scan every tracked project with a GitHub remote, label new agent PRs.
pub async fn run<I: crate::iterm::Iterm + Clone + 'static>(watcher: crate::watcher::Watcher<I>) {
    let mut scanner = Scanner::default();
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(600));
    loop {
        tick.tick().await;
        let projects: Vec<ProjectRecord> = watcher
            .projects
            .read()
            .await
            .map
            .values()
            .filter(|p| p.github.is_some())
            .cloned()
            .collect();
        for p in projects {
            let found = tokio::task::block_in_place(|| scanner.scan(&p));
            if found.is_empty() {
                continue;
            }
            let slug = p.github.as_ref().map(|g| g.slug()).unwrap_or_default();
            let mut labelled = Vec::new();
            for mut pr in found {
                match label(&slug, pr.number).await {
                    Ok(()) => pr.labeled = true,
                    Err(e) => tracing::warn!("label {slug}#{}: {e:#}", pr.number),
                }
                let _ = watcher.store.event(
                    "agent_pr",
                    None,
                    &format!(
                        "{} labeled={} ({} {})",
                        pr.url, pr.labeled, pr.provider, pr.session
                    ),
                );
                labelled.push(pr);
            }
            let mut book = watcher.projects.write().await;
            if let Some(r) = book.map.get_mut(&p.key) {
                r.agent_prs.extend(labelled);
                let _ = book.save(&p.key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_created_prs_not_mentions() {
        let claude = [
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"gh pr create --title fix --body 'follows https://github.com/acme/app/pull/3'"}}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"https://github.com/acme/app/pull/12\n"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Review https://github.com/acme/app/pull/40 next"}]}}"#,
        ]
        .join("\n");
        let found: Vec<u64> = detect(&claude).into_iter().map(|d| d.2).collect();
        assert_eq!(
            found,
            vec![12],
            "the created PR, not the one in --body nor a later mention"
        );

        let codex = [
            r#"{"type":"response_item","payload":{"type":"custom_tool_call","name":"exec","input":"tools.exec_command({cmd:\"gh pr create --fill\"})"}}"#,
            r#"{"type":"response_item","payload":{"type":"custom_tool_call_output","output":[{"type":"input_text","text":"https://github.com/acme/app/pull/77"}]}}"#,
        ]
        .join("\n");
        assert_eq!(
            detect(&codex)
                .into_iter()
                .map(|d| (d.0, d.1, d.2))
                .collect::<Vec<_>>(),
            vec![("acme".into(), "app".into(), 77)]
        );
        let far = format!(
            "gh pr create\n{}https://github.com/acme/app/pull/9",
            "x\n".repeat(10)
        );
        assert!(detect(&far).is_empty());
    }
}
