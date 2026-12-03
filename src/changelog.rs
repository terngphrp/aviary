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

/// Everything this agent did since its branch left the base branch: commits it
/// made, files still uncommitted, and one diff stat covering both. Comparing
/// against HEAD alone would show "no changes" the moment an agent commits.
pub fn summary(worktree: &Path) -> String {
    let base = crate::worktree::base_branch(worktree);
    // Where this branch forked from base. A repo with no main/master has no
    // fork point; then only uncommitted work (vs HEAD) can be shown.
    let (fork, since) = match git(worktree, &["merge-base", "HEAD", &base]) {
        Some(sha) => (sha, base),
        None => ("HEAD".to_string(), "HEAD".to_string()),
    };

    let commits = git(worktree, &["log", "--oneline", &format!("{fork}..HEAD")]).unwrap_or_default();
    let status = git(worktree, &["status", "--short"]).unwrap_or_default();
    let stat = git(worktree, &["diff", "--stat", &fork]).unwrap_or_default();

    let sections = [
        (format!("commits since {since}:"), commits),
        ("uncommitted:".to_string(), status),
        (format!("diff stat (vs {since}):"), stat),
    ];
    let shown: Vec<String> = sections
        .into_iter()
        .filter(|(_, body)| !body.trim().is_empty())
        .map(|(title, body)| format!("{title}\n{body}"))
        .collect();

    if shown.is_empty() {
        return "no changes yet (clean working tree)".to_string();
    }
    shown.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn run(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?} failed");
    }

    /// A repo on `main` with one commit, plus an agent worktree cut from it.
    fn repo_with_worktree(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("aviary-chlog-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("base.txt"), "base\n").unwrap();
        run(&repo, &["add", "."]);
        run(&repo, &["commit", "-q", "-m", "base"]);
        let wt = root.join("wt");
        run(&repo, &["worktree", "add", "-q", "-B", "aviary/a", wt.to_str().unwrap()]);
        (root, wt)
    }

    #[test]
    fn shows_work_the_agent_already_committed() {
        let (root, wt) = repo_with_worktree("committed");
        std::fs::write(wt.join("done.txt"), "shipped\n").unwrap();
        run(&wt, &["add", "."]);
        run(&wt, &["commit", "-q", "-m", "add done"]);

        let text = summary(&wt);

        assert!(text.contains("add done"), "commit subject missing:\n{text}");
        assert!(text.contains("done.txt"), "committed file missing:\n{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shows_uncommitted_work_alongside_commits() {
        let (root, wt) = repo_with_worktree("mixed");
        std::fs::write(wt.join("done.txt"), "shipped\n").unwrap();
        run(&wt, &["add", "."]);
        run(&wt, &["commit", "-q", "-m", "add done"]);
        std::fs::write(wt.join("wip.txt"), "draft\n").unwrap();

        let text = summary(&wt);

        assert!(text.contains("done.txt") && text.contains("wip.txt"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn without_a_base_branch_it_does_not_claim_to_compare_against_one() {
        let (root, wt) = repo_with_worktree("nobase");
        run(&root.join("repo"), &["branch", "-m", "main", "trunk"]);
        std::fs::write(wt.join("wip.txt"), "draft\n").unwrap();

        let text = summary(&wt);

        assert!(text.contains("wip.txt"), "{text}");
        assert!(!text.contains("main"), "{text}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn untouched_worktree_reports_no_changes() {
        let (root, wt) = repo_with_worktree("clean");

        assert!(summary(&wt).starts_with("no changes yet"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
