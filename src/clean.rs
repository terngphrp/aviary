//! `aviary clean` — reap stale worktrees and (opt-in) kill orphaned agents.
//!
//! After a fleet run, `.aviary/worktrees/*` accumulates throwaway worktrees and
//! the occasional lingering agent process whose cwd is still parked inside one.
//! This subcommand:
//!   1. parses `git worktree list` and removes every worktree under that dir
//!      whose branch is 0 commits ahead of main/master (nothing to lose),
//!   2. scans running processes (via `sysinfo`) for any whose cwd is under one of
//!      those *removed* worktrees, and — only with `--kill-orphans` — terminates
//!      them (SIGTERM, brief wait, SIGKILL).
//!
//! Orphan killing is DELIBERATELY conservative because `sysinfo` cwd readings are
//! unreliable (on macOS especially they can be stale or point at deleted dirs).
//! Three guards keep it from ever nuking an unrelated process (e.g. an MCP server):
//!   - the cwd must still exist on disk (filters stale/bogus readings),
//!   - the cwd must sit under a worktree we are actually removing (not any path
//!     that merely string-matches), and
//!   - killing requires the explicit `--kill-orphans` flag; by default orphans are
//!     only listed.
//!
//! `--dry-run` lists what *would* be removed/killed without touching anything.

use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

use sysinfo::{Pid, Signal, System};

/// One entry from `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// Short branch name (no `refs/heads/`), or `None` if detached.
    pub branch: Option<String>,
}

/// An orphan process discovered by the cwd scan.
#[derive(Debug, Clone)]
pub struct Orphan {
    pub pid: u32,
    pub name: String,
    pub cwd: PathBuf,
}

/// Strip a `refs/heads/` prefix from a porcelain branch line, leaving the short name.
pub fn short_branch(refname: &str) -> &str {
    refname.strip_prefix("refs/heads/").unwrap_or(refname)
}

/// Is `path` nested under `worktrees_dir` (and not the dir itself)?
pub fn under_worktrees(path: &Path, worktrees_dir: &Path) -> bool {
    path != worktrees_dir && path.starts_with(worktrees_dir)
}

/// Parse `git worktree list --porcelain` output into entries.
///
/// Porcelain blocks are separated by blank lines; each starts with a
/// `worktree <path>` line and may carry a `branch refs/heads/<name>` line.
/// A `detached` line (or simply no branch line) yields `branch: None`.
pub fn parse_worktree_list(porcelain: &str) -> Vec<Worktree> {
    let mut out = Vec::new();
    let mut path: Option<PathBuf> = None;
    let mut branch: Option<String> = None;

    let mut flush = |path: &mut Option<PathBuf>, branch: &mut Option<String>| {
        if let Some(p) = path.take() {
            out.push(Worktree {
                path: p,
                branch: branch.take(),
            });
        }
    };

    for line in porcelain.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            flush(&mut path, &mut branch);
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            // A new block began without a blank separator — flush the previous one.
            flush(&mut path, &mut branch);
            path = Some(PathBuf::from(p));
        } else if let Some(b) = line.strip_prefix("branch ") {
            branch = Some(short_branch(b).to_string());
        }
        // `HEAD ...`, `detached`, `bare`, `locked` lines are ignored.
    }
    flush(&mut path, &mut branch);
    out
}

/// A worktree counts as stale when it lives under the worktrees dir and its
/// branch sits 0 commits ahead of the base branch (so removing it loses no work).
pub fn is_stale(wt: &Worktree, worktrees_dir: &Path, commits_ahead: u32) -> bool {
    under_worktrees(&wt.path, worktrees_dir) && commits_ahead == 0
}

// ---- impure helpers (run git / inspect the OS) -----------------------------

/// Locate the main repo root (the top worktree), independent of which worktree
/// we're invoked from: `--git-common-dir` points at the main `.git`.
fn repo_root() -> crate::Result<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .map_err(|e| format!("git rev-parse: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "not a git repo: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    let common = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim().to_string());
    // <root>/.git -> <root>
    let root = common
        .parent()
        .filter(|_| common.file_name().is_some_and(|n| n == ".git"))
        .map(Path::to_path_buf)
        .unwrap_or(common);
    Ok(root)
}

/// Pick the base branch to compare against: prefer `main`, fall back to `master`.
fn base_branch(root: &Path) -> String {
    for cand in ["main", "master"] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["rev-parse", "--verify", "--quiet"])
            .arg(cand)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok {
            return cand.to_string();
        }
    }
    "main".to_string()
}

/// Count commits a worktree's branch is ahead of `base` (`base..branch`).
/// A detached or unknown branch returns 1 (treated as "has work", kept safe).
fn commits_ahead(root: &Path, base: &str, wt: &Worktree) -> u32 {
    let Some(branch) = &wt.branch else {
        return 1;
    };
    if branch == base {
        return 1; // never reap the base branch's own worktree
    }
    let range = format!("{base}..{branch}");
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-list", "--count"])
        .arg(&range)
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse::<u32>()
            .unwrap_or(1),
        _ => 1, // if we can't tell, err on the side of keeping it
    }
}

/// Scan all processes for any whose cwd is nested under `worktrees_dir`.
/// Skips our own process so `aviary clean` never targets itself, and skips any
/// reading whose cwd no longer exists on disk — `sysinfo` can report stale/bogus
/// cwds (notably on macOS), and a path pointing at an already-deleted worktree is
/// exactly such a false reading, never a live agent we should touch.
fn scan_orphans(worktrees_dir: &Path) -> Vec<Orphan> {
    let me = std::process::id();
    let sys = System::new_all();
    let mut out = Vec::new();
    for (pid, proc_) in sys.processes() {
        if pid.as_u32() == me {
            continue;
        }
        if let Some(cwd) = proc_.cwd() {
            if under_worktrees(cwd, worktrees_dir) && cwd.exists() {
                out.push(Orphan {
                    pid: pid.as_u32(),
                    name: proc_.name().to_string_lossy().to_string(),
                    cwd: cwd.to_path_buf(),
                });
            }
        }
    }
    out
}

/// Of the scanned orphans, the ones we may actually kill: those parked inside a
/// worktree we are about to remove. We never kill on a bare cwd match — only when
/// the process sits under one of the `removed` worktree paths.
pub fn killable_orphans<'a>(orphans: &'a [Orphan], removed: &[Worktree]) -> Vec<&'a Orphan> {
    orphans
        .iter()
        .filter(|o| removed.iter().any(|wt| o.cwd.starts_with(&wt.path)))
        .collect()
}

fn git_ok(root: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// SIGTERM, brief wait, then SIGKILL anything still alive.
fn kill_orphans(orphans: &[&Orphan]) {
    let mut sys = System::new_all();
    for o in orphans {
        let pid = Pid::from_u32(o.pid);
        if let Some(p) = sys.process(pid) {
            p.kill_with(Signal::Term);
            println!("  SIGTERM -> {} ({})", o.pid, o.name);
        }
    }
    if orphans.is_empty() {
        return;
    }
    std::thread::sleep(Duration::from_millis(500));
    sys.refresh_all();
    for o in orphans {
        let pid = Pid::from_u32(o.pid);
        if let Some(p) = sys.process(pid) {
            p.kill(); // SIGKILL
            println!("  SIGKILL -> {} ({})", o.pid, o.name);
        }
    }
}

/// Entry point for `aviary clean [--dry-run] [--kill-orphans]`.
pub fn run_clean(args: &[String]) -> crate::Result<()> {
    let dry_run = args.iter().any(|a| a == "--dry-run" || a == "-n");
    let kill = args.iter().any(|a| a == "--kill-orphans");

    let root = repo_root()?;
    let worktrees_dir = root.join(".aviary").join("worktrees");
    let base = base_branch(&root);

    println!(
        "aviary clean{}  repo={}  base={base}",
        if dry_run { " (dry-run)" } else { "" },
        root.display()
    );

    // Step 1: pick stale worktrees (the source of truth for what's "ours").
    let list = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .map_err(|e| format!("git worktree list: {e}"))?;
    if !list.status.success() {
        return Err(format!(
            "git worktree list failed: {}",
            String::from_utf8_lossy(&list.stderr).trim()
        )
        .into());
    }
    let worktrees = parse_worktree_list(&String::from_utf8_lossy(&list.stdout));

    let mut stale: Vec<Worktree> = Vec::new();
    for wt in &worktrees {
        if !under_worktrees(&wt.path, &worktrees_dir) {
            continue;
        }
        let ahead = commits_ahead(&root, &base, wt);
        if is_stale(wt, &worktrees_dir, ahead) {
            stale.push(wt.clone());
        } else {
            println!(
                "keep {} ({} commits ahead of {base})",
                wt.path.display(),
                ahead
            );
        }
    }

    if stale.is_empty() {
        println!("stale worktrees: none");
    } else {
        println!("stale worktrees:");
        for wt in &stale {
            let b = wt.branch.as_deref().unwrap_or("(detached)");
            println!("  {} [{}]", wt.path.display(), b);
        }
    }

    // Step 2: find orphan processes, then narrow to only those parked inside a
    // worktree we're actually removing. We never trust a bare cwd match.
    let orphans = scan_orphans(&worktrees_dir);
    let killable = killable_orphans(&orphans, &stale);
    if orphans.is_empty() {
        println!("orphan processes: none");
    } else {
        println!("orphan processes (in a stale worktree = killable):");
        for o in &orphans {
            let mark = if killable.iter().any(|k| k.pid == o.pid) {
                "kill"
            } else {
                "skip"
            };
            println!("  [{mark}] pid {} {} (cwd {})", o.pid, o.name, o.cwd.display());
        }
    }

    if dry_run {
        println!(
            "dry-run: would remove {} worktree(s); {} killable orphan(s){}.",
            stale.len(),
            killable.len(),
            if killable.is_empty() || kill {
                ""
            } else {
                " (need --kill-orphans)"
            }
        );
        return Ok(());
    }

    // Step 1 (apply): remove each stale worktree + its branch, then prune.
    for wt in &stale {
        let path_str = wt.path.to_string_lossy().to_string();
        if git_ok(&root, &["worktree", "remove", "--force", &path_str]) {
            println!("removed worktree {}", wt.path.display());
        } else {
            eprintln!("warn: could not remove worktree {}", wt.path.display());
            continue;
        }
        if let Some(branch) = &wt.branch {
            if git_ok(&root, &["branch", "-D", branch]) {
                println!("deleted branch {branch}");
            } else {
                eprintln!("warn: could not delete branch {branch}");
            }
        }
    }
    if !stale.is_empty() {
        git_ok(&root, &["worktree", "prune"]);
        println!("pruned worktree metadata");
    }

    // Step 2 (apply): only kill orphans inside removed worktrees, and only when
    // the operator explicitly opted in.
    if !killable.is_empty() {
        if kill {
            println!("killing orphan processes:");
            kill_orphans(&killable);
        } else {
            println!(
                "{} orphan(s) left running (pass --kill-orphans to terminate).",
                killable.len()
            );
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_branch_strips_refs_heads() {
        assert_eq!(short_branch("refs/heads/feature-x"), "feature-x");
        assert_eq!(short_branch("refs/heads/aviary/clean"), "aviary/clean");
        assert_eq!(short_branch("main"), "main");
    }

    #[test]
    fn under_worktrees_matches_nested_only() {
        let dir = Path::new("/repo/.aviary/worktrees");
        assert!(under_worktrees(
            Path::new("/repo/.aviary/worktrees/task-1"),
            dir
        ));
        assert!(under_worktrees(
            Path::new("/repo/.aviary/worktrees/task-1/src"),
            dir
        ));
        // the dir itself does not count
        assert!(!under_worktrees(dir, dir));
        // outside the dir
        assert!(!under_worktrees(Path::new("/repo/src"), dir));
        assert!(!under_worktrees(Path::new("/other/worktrees/x"), dir));
    }

    #[test]
    fn parse_worktree_list_porcelain() {
        let input = "\
worktree /repo
HEAD aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
branch refs/heads/main

worktree /repo/.aviary/worktrees/task-1
HEAD bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
branch refs/heads/aviary/task-1

worktree /repo/.aviary/worktrees/detached
HEAD cccccccccccccccccccccccccccccccccccccccc
detached
";
        let got = parse_worktree_list(input);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].path, PathBuf::from("/repo"));
        assert_eq!(got[0].branch.as_deref(), Some("main"));
        assert_eq!(
            got[1].path,
            PathBuf::from("/repo/.aviary/worktrees/task-1")
        );
        assert_eq!(got[1].branch.as_deref(), Some("aviary/task-1"));
        assert_eq!(
            got[2].path,
            PathBuf::from("/repo/.aviary/worktrees/detached")
        );
        assert_eq!(got[2].branch, None);
    }

    #[test]
    fn parse_handles_trailing_block_without_blank_line() {
        let input = "\
worktree /repo
branch refs/heads/main
worktree /repo/.aviary/worktrees/task-2
branch refs/heads/task-2";
        let got = parse_worktree_list(input);
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].branch.as_deref(), Some("task-2"));
    }

    #[test]
    fn killable_only_inside_removed_worktrees() {
        let removed = vec![Worktree {
            path: PathBuf::from("/repo/.aviary/worktrees/task-1"),
            branch: Some("task-1".into()),
        }];
        let orphans = vec![
            // inside a removed worktree -> killable
            Orphan {
                pid: 100,
                name: "claude".into(),
                cwd: PathBuf::from("/repo/.aviary/worktrees/task-1/src"),
            },
            // a real MCP server elsewhere that sysinfo mis-reported under a
            // *different* (already-gone) worktree -> NOT killable
            Orphan {
                pid: 200,
                name: "bun".into(),
                cwd: PathBuf::from("/repo/.aviary/worktrees/alpha"),
            },
        ];
        let targets = killable_orphans(&orphans, &removed);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].pid, 100);
    }

    #[test]
    fn is_stale_only_when_under_dir_and_zero_ahead() {
        let dir = Path::new("/repo/.aviary/worktrees");
        let inside = Worktree {
            path: PathBuf::from("/repo/.aviary/worktrees/task-1"),
            branch: Some("task-1".into()),
        };
        let outside = Worktree {
            path: PathBuf::from("/repo"),
            branch: Some("main".into()),
        };
        // under the dir, 0 ahead -> stale
        assert!(is_stale(&inside, dir, 0));
        // under the dir but has unmerged work -> keep
        assert!(!is_stale(&inside, dir, 3));
        // not under the dir, even at 0 ahead -> keep
        assert!(!is_stale(&outside, dir, 0));
    }
}
