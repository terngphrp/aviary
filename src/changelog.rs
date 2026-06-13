//! Per-agent change log: what did this agent touch in its worktree?

use std::{path::Path, process::Command};

fn git(worktree: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(worktree)
        .args(args)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        None
    }
}

/// A human-readable summary of working-tree changes vs HEAD.
pub fn summary(worktree: &Path) -> String {
    let status = git(worktree, &["status", "--short"]).unwrap_or_default();
    let stat = git(worktree, &["diff", "--stat", "HEAD"]).unwrap_or_default();

    if status.trim().is_empty() && stat.trim().is_empty() {
        return "no changes yet (clean working tree)".to_string();
    }

    let mut out = String::new();
    if !status.trim().is_empty() {
        out.push_str("changed files:\n");
        out.push_str(&status);
        out.push_str("\n\n");
    }
    if !stat.trim().is_empty() {
        out.push_str("diff stat (vs HEAD):\n");
        out.push_str(&stat);
    }
    out
}
