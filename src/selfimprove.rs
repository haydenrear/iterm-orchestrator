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
    crate::throttle::spawn_slot_blocking();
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
    let seed: [(&str, &str); 5] = [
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
        (
            "wiki/pain-points.md",
            "# Pain points across projects\n\nProblems seen in more than one project, or in a skill/plugin/method we share. Each: symptom, projects and sessions as evidence, frequency.\n",
        ),
        (
            "wiki/candidates.md",
            "# Improvement candidates across projects\n\nEach: the change, the pain points it removes, where it lands (which skill, plugin, CLAUDE.md, process), status (proposed -> shared with the user -> issue opened <url> -> done | rejected).\n",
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

/// Create a project's notes directory with its pages, never overwriting the agent's edits.
pub fn ensure_project(dir: &Path, p: &crate::project::ProjectRecord) -> Result<std::path::PathBuf> {
    let d = dir.join("projects").join(p.si_dir());
    std::fs::create_dir_all(&d)?;
    let repo = p
        .github
        .as_ref()
        .map(|g| g.slug())
        .unwrap_or_else(|| "(no GitHub remote)".into());
    let pages = [
        ("README.md", format!(
            "# {name}\n\nProject key `{key}` · repository {repo}\nCheckouts: {roots}\n\nWhat the project is, its conventions, who works on it (agents, worktrees). Kept under 60 lines by the agent.\n",
            name = p.name, key = p.key, roots = p.roots.join(", ")
        )),
        ("pain-points.md", "# Pain points\n\nObserved problems in this project, merged not appended. Each: what happens, evidence (session id, date, PR/issue), how often, since when.\n".to_string()),
        ("candidates.md", "# Improvement candidates\n\nEach: the change, the pain point it removes, status (proposed -> shared with the user -> issue opened <url> -> done | rejected), evidence.\n".to_string()),
        ("sessions.md", "# Harvested sessions\n\nDated DANGLING / DEFECTS / FRICTION / PROPOSALS from sessions the user closed with a harvest. Last 30 days in full, older ones one line each.\n".to_string()),
        ("log.md", "# Log\n\nOne dated line per review; fixed pain points are recorded here once when removed.\n".to_string()),
    ];
    for (name, text) in pages {
        let f = d.join(name);
        if !f.exists() {
            std::fs::write(&f, text)?;
        }
    }
    Ok(d)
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
