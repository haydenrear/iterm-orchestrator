//! `~/.iterm-orchestrator/self-improvement/`: a git repository the orchestrator agent writes (the
//! cross-project wiki, per-project findings, daily rundowns) and the daemon commits after each run.

use anyhow::Result;
use std::path::Path;
use std::process::Command;

const AUTHOR: [&str; 4] = [
    "-c",
    "user.name=iterm-orchestrator",
    "-c",
    "user.email=iterm-orchestrator@localhost",
];

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(AUTHOR)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Create the layout and the repository if missing. Never overwrites the agent's files.
pub fn init(dir: &Path) -> Result<()> {
    for d in ["wiki/plugins", "projects", "daily"] {
        std::fs::create_dir_all(dir.join(d))?;
    }
    let seed: [(&str, &str); 3] = [
        (
            "README.md",
            include_str!("../templates/self-improvement/README.md"),
        ),
        (
            ".gitignore",
            include_str!("../templates/self-improvement/gitignore"),
        ),
        (
            "wiki/index.md",
            "# Wiki index\n\nOne line per page. Maintained by the daily run.\n",
        ),
    ];
    for (rel, text) in seed {
        let p = dir.join(rel);
        if !p.exists() {
            std::fs::write(&p, text)?;
        }
    }
    if !dir.join(".git").exists() && git(dir, &["init", "-q", "-b", "main"]).is_some() {
        commit(dir, "Initialise self-improvement repository", None);
    }
    Ok(())
}

/// Commit everything that changed. Returns the new commit id when there was something to commit.
pub fn commit(dir: &Path, message: &str, remote: Option<&str>) -> Option<String> {
    git(dir, &["add", "-A"])?;
    if git(dir, &["diff", "--cached", "--quiet"]).is_some() {
        return None; // nothing staged
    }
    git(dir, &["commit", "-q", "-m", message])?;
    let id = git(dir, &["rev-parse", "--short", "HEAD"]);
    if let Some(url) = remote {
        if git(dir, &["remote", "get-url", "origin"]).is_none() {
            let _ = git(dir, &["remote", "add", "origin", url]);
        }
        if git(dir, &["push", "-q", "origin", "HEAD:main"]).is_none() {
            tracing::warn!("self-improvement: push to {url} failed");
        }
    }
    id
}

/// The last `n` commits, one line each.
#[allow(dead_code)]
pub fn log(dir: &Path, n: usize) -> Vec<String> {
    git(dir, &["log", "--oneline", &format!("-{n}")])
        .map(|s| s.lines().map(String::from).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_commits_and_commit_is_idempotent() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("si");
        init(&dir).unwrap();
        assert!(dir.join("wiki/index.md").exists() && dir.join("README.md").exists());
        if !dir.join(".git").exists() {
            return; // no git on this machine
        }
        assert_eq!(log(&dir, 5).len(), 1);
        assert!(commit(&dir, "nothing", None).is_none());
        std::fs::write(dir.join("wiki/patterns.md"), "# Patterns\n").unwrap();
        assert!(commit(&dir, "hourly 2026-10-24", None).is_some());
        assert_eq!(log(&dir, 5).len(), 2);
        init(&dir).unwrap();
        assert_eq!(log(&dir, 5).len(), 2);
    }
}
