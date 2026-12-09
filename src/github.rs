//! GitHub through the user's `gh` login: open PRs and issues per project, and issue creation that
//! refuses duplicates (an open issue with the same title is returned instead of a new one).

use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

async fn gh(args: &[&str], stdin: Option<&str>) -> Result<String> {
    crate::throttle::spawn_slot().await;
    let mut child = Command::new("gh")
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("spawn gh (is the GitHub CLI installed and logged in?)")?;
    if let (Some(text), Some(mut w)) = (stdin, child.stdin.take()) {
        w.write_all(text.as_bytes()).await?;
    }
    let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .map_err(|_| anyhow!("gh {} timed out", args.join(" ")))??;
    if !out.status.success() {
        return Err(anyhow!(
            "gh {} failed: {}",
            args.first().copied().unwrap_or(""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or(Value::Null)
}

pub async fn pr_list(slug: &str, state: &str) -> Result<Value> {
    Ok(json(
        &gh(
            &[
                "pr", "list", "-R", slug, "--state", state, "--limit", "50", "--json",
                "number,title,author,headRefName,isDraft,reviewDecision,createdAt,updatedAt,url,labels",
            ],
            None,
        )
        .await?,
    ))
}

pub async fn pr_view(slug: &str, number: u64) -> Result<Value> {
    Ok(json(
        &gh(
            &[
                "pr", "view", &number.to_string(), "-R", slug, "--json",
                "number,title,body,author,state,headRefName,baseRefName,files,reviews,comments,statusCheckRollup,url",
            ],
            None,
        )
        .await?,
    ))
}

pub async fn issue_list(slug: &str, search: &str) -> Result<Value> {
    let mut args = vec![
        "issue",
        "list",
        "-R",
        slug,
        "--state",
        "open",
        "--limit",
        "50",
        "--json",
        "number,title,url,labels,createdAt,author",
    ];
    if !search.is_empty() {
        args.push("--search");
        args.push(search);
    }
    Ok(json(&gh(&args, None).await?))
}

/// An open issue with exactly this title, if any.
pub fn find_same_title(issues: &Value, title: &str) -> Option<String> {
    let t = title.trim().to_lowercase();
    issues.as_array()?.iter().find_map(|i| {
        (i["title"].as_str()?.trim().to_lowercase() == t)
            .then(|| i["url"].as_str().map(String::from))?
    })
}

/// Open an issue unless an open one with the same title exists. Returns (url, created).
pub async fn issue_create(
    slug: &str,
    title: &str,
    body: &str,
    labels: &[String],
) -> Result<(String, bool)> {
    let existing = issue_list(slug, &format!("in:title {title}")).await?;
    if let Some(url) = find_same_title(&existing, title) {
        return Ok((url, false));
    }
    let mut args: Vec<String> = vec![
        "issue".into(),
        "create".into(),
        "-R".into(),
        slug.into(),
        "--title".into(),
        title.into(),
        "--body-file".into(),
        "-".into(),
    ];
    for l in labels {
        args.push("--label".into());
        args.push(l.clone());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = match gh(&refs, Some(body)).await {
        Ok(o) => o,
        // Missing labels are the common failure: retry without them rather than lose the issue.
        Err(e) if !labels.is_empty() && e.to_string().contains("label") => {
            let n = refs.len() - labels.len() * 2;
            gh(&refs[..n], Some(body)).await?
        }
        Err(e) => return Err(e),
    };
    let url = out
        .lines()
        .rev()
        .find(|l| l.starts_with("https://"))
        .unwrap_or(out.trim())
        .to_string();
    Ok((url, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_title_is_case_and_space_insensitive() {
        let v = serde_json::json!([{ "title": "Self-improvement: retry flake ", "url": "u1" }, { "title": "other", "url": "u2" }]);
        assert_eq!(
            find_same_title(&v, "self-improvement: Retry flake").as_deref(),
            Some("u1")
        );
        assert_eq!(find_same_title(&v, "nope"), None);
    }
}
