//! Which directories Claude Code already trusts, read-only (issue #35).
//!
//! A daemon-launched Claude session given `--add-dir` for a folder the user never trusted stops on
//! Claude Code's trust dialog, and nobody is there to answer it. The daemon must not grant trust
//! on the user's behalf (it never writes `~/.claude.json`), so it passes only folders that are
//! already trusted and reports the rest for the user to trust by hand.
//!
//! A folder counts as trusted when it, or the nearest ancestor before a git boundary, is trusted:
//! walking up from the folder, the first trusted folder wins, and a folder with its own `.git`
//! (a nested repository, a linked worktree, a submodule) that is not itself trusted stops the walk.
//! Trusted means `hasTrustDialogAccepted: true` in `~/.claude.json`, or an interactive Claude Code
//! transcript for that folder: newer Claude Code no longer sets the flag for interactive runs, and
//! an interactive session could only have started past the trust prompt.

use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};

/// Claude Code's global config: `$CLAUDE_CONFIG_DIR/.claude.json`, else `~/.claude.json`.
pub fn claude_json_path() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default())
        .join(".claude.json")
}

/// The folders `~/.claude.json` marks `hasTrustDialogAccepted: true`. Never writes.
pub fn accepted_folders() -> HashSet<String> {
    std::fs::read_to_string(claude_json_path())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("projects")?.as_object().cloned())
        .map(|m| {
            m.into_iter()
                .filter(|(_, p)| p["hasTrustDialogAccepted"].as_bool() == Some(true))
                .map(|(k, _)| k)
                .collect()
        })
        .unwrap_or_default()
}

/// Newer Claude Code versions no longer set `hasTrustDialogAccepted`; an interactive (non `-p`)
/// session that saved a transcript in the folder could only have started past the trust prompt.
pub fn interactive_transcript_exists(dir: &Path) -> bool {
    interactive_transcript_in(&crate::project::claude_projects_dir(), dir)
}

fn interactive_transcript_in(projects: &Path, dir: &Path) -> bool {
    let slug = crate::project::claude_slug(&dir.to_string_lossy());
    std::fs::read_dir(projects.join(slug))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .any(|e| {
            std::fs::File::open(e.path())
                .map(|f| {
                    std::io::BufReader::new(f)
                        .lines()
                        .take(50)
                        .map_while(Result::ok)
                        .any(|l| l.contains(r#""entrypoint":"cli""#))
                })
                .unwrap_or(false)
        })
}

/// Whether Claude Code trusts `dir` itself (not its ancestors).
pub fn folder_trusted(accepted: &HashSet<String>, dir: &Path) -> bool {
    accepted.contains(dir.to_string_lossy().as_ref()) || interactive_transcript_exists(dir)
}

/// Whether `dir` is trusted directly or through an ancestor in the same repository.
/// `trusted` answers for one folder; `cache` remembers its answers across calls.
fn under_trust(
    dir: &Path,
    trusted: &mut dyn FnMut(&Path) -> bool,
    cache: &mut HashMap<PathBuf, bool>,
) -> bool {
    let mut d = Some(dir);
    while let Some(here) = d {
        let ok = *cache
            .entry(here.to_path_buf())
            .or_insert_with(|| trusted(here));
        if ok {
            return true;
        }
        if here.join(".git").exists() {
            return false; // its own repository, and not trusted
        }
        d = here.parent();
    }
    false
}

/// `dirs` split into the ones safe to pass as `--add-dir` and the trusted-nowhere rest, both
/// sorted and deduplicated. Missing folders are dropped from both.
pub fn partition(
    dirs: impl IntoIterator<Item = String>,
    trusted: &mut dyn FnMut(&Path) -> bool,
) -> (Vec<String>, Vec<String>) {
    let mut all: Vec<String> = dirs.into_iter().filter(|d| Path::new(d).is_dir()).collect();
    all.sort();
    all.dedup();
    let mut cache = HashMap::new();
    all.into_iter()
        .partition(|d| under_trust(Path::new(d), trusted, &mut cache))
}

/// `partition` against the live `~/.claude.json` and transcripts.
pub fn partition_live(dirs: impl IntoIterator<Item = String>) -> (Vec<String>, Vec<String>) {
    let accepted = accepted_folders();
    partition(dirs, &mut |d| folder_trusted(&accepted, d))
}

/// The paragraph appended to a run's task when folders were left out, so the orchestrator can
/// report them.
pub fn skipped_note(skipped: &[String]) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    Some(format!(
        "\n\nNote from the daemon: these folders were NOT passed to you with --add-dir because Claude Code \
has not trusted them, and an untrusted --add-dir stops an unattended session on the trust dialog. \
Mention them in your report so the user can trust each one by hand (run `claude` there once and accept): {}",
        skipped.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn nested_repo_skipped_plain_subdir_kept_missing_dropped() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("root");
        let plain = root.join("src/sub");
        let nested = root.join(".skill-manager/plugins/tla-spec-dev");
        let inside_nested = nested.join("skills");
        let worktree = t.path().join("root-worktrees/fix");
        for d in [&plain, &inside_nested, &worktree] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(nested.join(".git")).unwrap();
        std::fs::write(worktree.join(".git"), "gitdir: elsewhere").unwrap();
        let missing = root.join("gone");

        let accepted: HashSet<String> = [s(&root)].into();
        let mut asked = 0;
        let (keep, skip) = partition(
            [
                s(&root),
                s(&plain),
                s(&plain), // duplicate
                s(&nested),
                s(&inside_nested),
                s(&worktree),
                s(&missing),
            ],
            &mut |d| {
                asked += 1;
                accepted.contains(&s(d))
            },
        );
        let mut want_keep = vec![s(&root), s(&plain)];
        want_keep.sort();
        let mut want_skip = vec![s(&nested), s(&inside_nested), s(&worktree)];
        want_skip.sort();
        assert_eq!(keep, want_keep);
        assert_eq!(skip, want_skip);
        assert!(asked < 20, "answers are cached per folder, asked {asked}");
    }

    #[test]
    fn trusted_nested_repo_and_trusted_ancestor_of_root() {
        let t = tempfile::tempdir().unwrap();
        let outer = t.path().join("outer");
        let repo = outer.join("repo");
        let nested = repo.join("plugins/unit");
        std::fs::create_dir_all(nested.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        // A trusted nested repo is kept; a repo under a trusted non-repo folder is not.
        let accepted: HashSet<String> = [s(&outer), s(&nested)].into();
        let (keep, skip) = partition([s(&nested), s(&repo)], &mut |d| accepted.contains(&s(d)));
        assert_eq!(keep, vec![s(&nested)]);
        assert_eq!(skip, vec![s(&repo)]);
    }

    #[test]
    fn interactive_transcript_counts_as_trusted() {
        let t = tempfile::tempdir().unwrap();
        let projects = t.path().join("projects");
        let dir = t.path().join("home");
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        let slug_dir = projects.join(crate::project::claude_slug(&s(&dir)));
        std::fs::create_dir_all(&slug_dir).unwrap();
        std::fs::write(slug_dir.join("a.jsonl"), "{\"entrypoint\":\"sdk-cli\"}\n").unwrap();
        assert!(
            !interactive_transcript_in(&projects, &dir),
            "-p runs do not count"
        );
        std::fs::write(slug_dir.join("b.jsonl"), "{\"entrypoint\":\"cli\"}\n").unwrap();
        assert!(interactive_transcript_in(&projects, &dir));
    }

    #[test]
    fn note_lists_skipped() {
        assert!(skipped_note(&[]).is_none());
        let n = skipped_note(&["/a".into(), "/b".into()]).unwrap();
        assert!(n.contains("/a, /b"));
    }
}
