//! Thin wrappers over `git worktree`. v0.1 cuts a plain worktree per agent;
//! the warm pool (treehouse-style) is deferred to v1 (ADR-002).

use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Ensure an isolated worktree at `dest` on branch `branch`, cut from `repo`.
/// Idempotent: if `dest` already exists it is reused (so re-runs don't fail).
pub fn ensure(repo: &Path, branch: &str, dest: &Path) -> crate::Result<PathBuf> {
    if dest.exists() {
        return Ok(dest.to_path_buf());
    }
    // The dir is gone but git may still have it registered (e.g. a previous run's
    // `.aviary/` was `rm -rf`'d without `git worktree prune`). Left alone, that makes
    // `worktree add` fail with "branch already used by worktree". Prune clears such
    // stale registrations and is a no-op for live worktrees.
    let _ = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["worktree", "prune"])
        .output();

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Use -B so an existing branch is reset onto current HEAD rather than erroring.
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("worktree")
        .arg("add")
        .arg("-B")
        .arg(branch)
        .arg(dest)
        .output()
        .map_err(|e| format!("git worktree add: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "git worktree add failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(dest.to_path_buf())
}

/// Remove a worktree (force). v0.1 does not call this on exit — cleanup is the
/// job of `aviary clean` in v0.3. Exposed for that future use + tests.
pub fn remove(repo: &Path, dest: &Path) -> crate::Result<()> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .arg("worktree")
        .arg("remove")
        .arg("--force")
        .arg(dest)
        .output()
        .map_err(|e| format!("git worktree remove: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git worktree remove failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    Ok(())
}

/// The branch agents' work is compared against and merged into: `main`, else
/// `master`. Used by the change log, `harvest` and `clean` so they all agree.
pub fn base_branch(repo: &Path) -> String {
    for cand in ["main", "master"] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["rev-parse", "--verify", "--quiet", cand])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok {
            return cand.to_string();
        }
    }
    "main".to_string()
}
