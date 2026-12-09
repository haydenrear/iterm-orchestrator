//! Disk facts for the orchestrator agent's cleanup recommendations: free space per volume, and
//! the sizes of what agents pile up on this machine (worktrees and whether their branch is
//! merged, build outputs inside tracked projects, agent transcripts, package caches, Docker).
//! Measuring only; the agent recommends and the user deletes.

use serde::Serialize;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
    pub note: String,
}

async fn run(bin: &str, args: &[&str], secs: u64) -> Option<String> {
    crate::throttle::spawn_slot().await;
    let out = tokio::time::timeout(
        Duration::from_secs(secs),
        Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    .ok()?
    .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `du -sk`, bounded: a path that takes longer than 30 s is reported as unknown (0).
async fn du(path: &str) -> u64 {
    run("du", &["-sk", path], 30)
        .await
        .and_then(|o| o.split_whitespace().next()?.parse::<u64>().ok())
        .map(|k| k * 1024)
        .unwrap_or(0)
}

/// `df -k` rows for local volumes: (mount, size, used, available).
pub fn parse_df(text: &str) -> Vec<(String, u64, u64, u64)> {
    text.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 || !f[0].starts_with("/dev/") {
                return None;
            }
            let k = |i: usize| f[i].parse::<u64>().ok().map(|v| v * 1024);
            Some((f[f.len() - 1].to_string(), k(1)?, k(2)?, k(3)?))
        })
        .collect()
}

pub async fn report(projects: &[crate::project::ProjectRecord]) -> serde_json::Value {
    let volumes: Vec<serde_json::Value> = parse_df(&run("df", &["-k"], 10).await.unwrap_or_default())
        .into_iter()
        .filter(|(m, ..)| m == "/" || m.starts_with("/Volumes/") || m == "/System/Volumes/Data")
        .map(|(m, size, used, avail)| serde_json::json!({ "mount": m, "size": size, "used": used, "available": avail, "used_pct": used * 100 / size.max(1) }))
        .collect();
    let mut items: Vec<Item> = Vec::new();
    let home = dirs::home_dir().unwrap_or_default();
    for p in projects {
        for (wt, w) in &p.worktrees {
            if !Path::new(wt).is_dir() {
                continue;
            }
            let merged = match (&w.branch, p.primary_root()) {
                (Some(b), Some(root)) => run(
                    "git",
                    &["-C", root, "branch", "--merged", "HEAD", "--list", b],
                    10,
                )
                .await
                .map(|o| !o.trim().is_empty())
                .unwrap_or(false),
                _ => false,
            };
            items.push(Item {
                path: wt.clone(),
                kind: "worktree".into(),
                bytes: du(wt).await,
                note: format!(
                    "{} branch {}{}",
                    p.name,
                    w.branch.as_deref().unwrap_or("?"),
                    if merged { " (merged)" } else { "" }
                ),
            });
        }
        for root in &p.roots {
            for sub in [
                "target",
                "node_modules",
                "build",
                ".gradle",
                "test_graph/build",
                "dist",
                ".venv",
            ] {
                let path = format!("{root}/{sub}");
                if Path::new(&path).is_dir() {
                    items.push(Item {
                        path: path.clone(),
                        kind: "build-output".into(),
                        bytes: du(&path).await,
                        note: p.name.clone(),
                    });
                }
            }
        }
    }
    let caches = [
        (".claude/projects", "agent-transcripts"),
        (".codex/sessions", "agent-transcripts"),
        (".cargo/registry", "package-cache"),
        (".npm", "package-cache"),
        (".cache/uv", "package-cache"),
        (".gradle/caches", "package-cache"),
        ("Library/Caches", "os-cache"),
        (".skill-manager/cache", "package-cache"),
    ];
    for (rel, kind) in caches {
        let path = home.join(rel);
        if path.is_dir() {
            let ps = path.to_string_lossy().into_owned();
            items.push(Item {
                path: ps.clone(),
                kind: kind.into(),
                bytes: du(&ps).await,
                note: String::new(),
            });
        }
    }
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes));
    let docker = run("docker", &["system", "df"], 20)
        .await
        .unwrap_or_else(|| "docker not answering".into());
    serde_json::json!({ "volumes": volumes, "largest": items, "docker_system_df": docker })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_df() {
        let t = "Filesystem 1024-blocks Used Available Capacity iused ifree %iused Mounted on\n/dev/disk3s1s1 971350180 10804332 392811068 3% 425640 3928110680 0% /\nmap auto_home 0 0 0 100% 0 0 - /System/Volumes/Data/home\n/dev/disk5s1 1000000 900000 100000 90% 1 1 0% /Volumes/dev\n";
        let v = parse_df(t);
        assert_eq!(v.len(), 2);
        assert_eq!(v[1].0, "/Volumes/dev");
        assert_eq!(v[1].3, 100000 * 1024);
    }
}
