//! Which directories Claude Code already trusts, read-only (issue #35).
//!
//! A daemon-launched Claude session given `--add-dir` for a folder the user never trusted stops on
//! Claude Code's trust dialog, and nobody is there to answer it. The daemon must not grant trust
//! on the user's behalf (it never writes `~/.claude.json`), so it passes only folders that are
//! already trusted and reports the rest for the user to trust by hand.
//!
//! This mirrors Claude Code's own check (2.1.335, read from the binary: `uUn`/`FT`/`NT`). Trust
//! lives in `~/.claude.json` as `projects[<path>].hasTrustDialogAccepted: true`. A folder is
//! trusted when, after resolving symlinks:
//! - walking up from it, a folder is trusted before the walk leaves its git repository (outside
//!   any repository the walk goes up to `/`), or
//! - it is in a linked worktree whose main repository is trusted: Claude Code keys a repository's
//!   trust by its canonical root ("Yes, I trust this folder and its repository").
//!
//! A nested repository or submodule is its own repository, so a trusted outer folder does not
//! cover it. Transcripts play no part in Claude Code's check, so they play none here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Claude Code's global config: `$CLAUDE_CONFIG_DIR/.claude.json`, else `~/.claude.json`.
pub fn claude_json_path() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::home_dir().unwrap_or_default())
        .join(".claude.json")
}

/// The folders `~/.claude.json` marks `hasTrustDialogAccepted: true`. Never writes. A missing or
/// unreadable file gives the empty set, so every folder is left out (fails closed).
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

/// The main repository root of a linked worktree at `dir` (whose `.git` is a file naming
/// `<main>/.git/worktrees/<n>`, with a `commondir` file there). `None` for a normal repository,
/// a submodule (its gitdir has no `commondir`) or anything unreadable.
fn main_repo_of_worktree(dir: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(dir.join(".git")).ok()?;
    let gitdir = dir.join(text.trim().strip_prefix("gitdir:")?.trim());
    let common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = std::fs::canonicalize(gitdir.join(common.trim())).ok()?;
    if common.file_name()? != ".git" {
        return None; // a bare or relocated git dir: no worktree root to key on
    }
    common.parent().map(Path::to_path_buf)
}

/// Whether `dir` (already canonical) is trusted directly, through an ancestor in the same
/// repository, or through its worktree's main repository. `trusted` answers for one folder;
/// `cache` remembers whole-walk answers per folder across calls.
fn under_trust(
    dir: &Path,
    trusted: &mut dyn FnMut(&Path) -> bool,
    cache: &mut HashMap<PathBuf, bool>,
) -> bool {
    if let Some(&ok) = cache.get(dir) {
        return ok;
    }
    let ok = if trusted(dir) {
        true
    } else if dir.join(".git").exists() {
        // Its own repository: the walk ends here, but a linked worktree inherits its main
        // repository's trust.
        main_repo_of_worktree(dir).is_some_and(|m| trusted(&m))
    } else {
        dir.parent().is_some_and(|p| under_trust(p, trusted, cache))
    };
    cache.insert(dir.to_path_buf(), ok);
    ok
}

/// `dirs` split into the ones safe to pass as `--add-dir` and the trusted-nowhere rest, both
/// sorted and deduplicated by their resolved path (symlinks followed, as Claude Code does).
/// Missing folders are dropped from both.
pub fn partition(
    dirs: impl IntoIterator<Item = String>,
    trusted: &mut dyn FnMut(&Path) -> bool,
) -> (Vec<String>, Vec<String>) {
    let mut all: Vec<PathBuf> = dirs
        .into_iter()
        .filter_map(|d| std::fs::canonicalize(d).ok())
        .filter(|p| p.is_dir())
        .collect();
    all.sort();
    all.dedup();
    let mut cache = HashMap::new();
    let (keep, skip): (Vec<PathBuf>, Vec<PathBuf>) = all
        .into_iter()
        .partition(|d| under_trust(d, trusted, &mut cache));
    let s = |v: Vec<PathBuf>| {
        let mut v: Vec<String> = v
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    (s(keep), s(skip))
}

/// `partition` against the live `~/.claude.json`.
pub fn partition_live(dirs: impl IntoIterator<Item = String>) -> (Vec<String>, Vec<String>) {
    let accepted = accepted_folders();
    partition(dirs, &mut |d| {
        accepted.contains(d.to_string_lossy().as_ref())
    })
}

/// Whether Claude Code trusts `dir`, by the same rules as `partition_live` (for `doctor`).
pub fn trusted_live(dir: &Path) -> bool {
    let (keep, _) = partition_live([dir.to_string_lossy().into_owned()]);
    !keep.is_empty()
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

    /// A temp dir and its resolved path (macOS's /var is a symlink to /private/var).
    fn tempdir() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let p = std::fs::canonicalize(t.path()).unwrap();
        (t, p)
    }

    #[test]
    fn nested_repo_skipped_plain_subdir_kept_missing_dropped() {
        let (_guard, t) = tempdir();
        let root = t.join("root");
        let plain = root.join("src/sub");
        let nested = root.join(".skill-manager/plugins/tla-spec-dev");
        let inside_nested = nested.join("skills");
        let worktree = t.join("root-worktrees/fix");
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
        let (_guard, t) = tempdir();
        let outer = t.join("outer");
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
    fn worktree_of_trusted_repo_kept_submodule_and_untrusted_worktree_not() {
        let (_guard, t) = tempdir();
        let main = t.join("main");
        let other = t.join("other");
        let wt = t.join("main-worktrees/fix");
        let wt_other = t.join("other-worktrees/fix");
        let sub = main.join("vendor/lib");
        for d in [&wt, &wt_other] {
            std::fs::create_dir_all(d).unwrap();
        }
        for (repo, w, name) in [(&main, &wt, "fix"), (&other, &wt_other, "fix")] {
            let g = repo.join(".git/worktrees").join(name);
            std::fs::create_dir_all(&g).unwrap();
            std::fs::write(g.join("commondir"), "../..\n").unwrap();
            std::fs::write(w.join(".git"), format!("gitdir: {}\n", s(&g))).unwrap();
        }
        // A submodule: .git file pointing into the superproject's modules, no commondir.
        let m = main.join(".git/modules/lib");
        std::fs::create_dir_all(&m).unwrap();
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join(".git"), "gitdir: ../../.git/modules/lib\n").unwrap();

        let accepted: HashSet<String> = [s(&main)].into();
        let (keep, skip) = partition([s(&wt), s(&wt.join("")), s(&wt_other), s(&sub)], &mut |d| {
            accepted.contains(&s(d))
        });
        assert_eq!(
            keep,
            vec![s(&wt)],
            "worktree of a trusted repo is kept, once"
        );
        let mut want_skip = vec![s(&wt_other), s(&sub)];
        want_skip.sort();
        assert_eq!(skip, want_skip);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_is_judged_at_its_target() {
        let (_guard, t) = tempdir();
        let trusted_side = t.join("trusted");
        let target = t.join("elsewhere/sub");
        std::fs::create_dir_all(&trusted_side).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        let link = trusted_side.join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let accepted: HashSet<String> = [s(&trusted_side)].into();
        let (keep, skip) = partition([s(&link)], &mut |d| accepted.contains(&s(d)));
        assert!(
            keep.is_empty(),
            "trust next to the link does not cover its target"
        );
        assert_eq!(skip, vec![s(&target)]);
    }

    #[test]
    fn note_lists_skipped() {
        assert!(skipped_note(&[]).is_none());
        let n = skipped_note(&["/a".into(), "/b".into()]).unwrap();
        assert!(n.contains("/a, /b"));
    }
}
