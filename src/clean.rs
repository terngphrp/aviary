//! `aviary clean` — reap stale worktrees and (opt-in) kill orphaned agents.
//!
//! After a fleet run, `.aviary/worktrees/*` accumulates throwaway worktrees and
//! the occasional lingering agent process. This subcommand:
//!   1. parses `git worktree list` and removes every worktree under that dir
//!      whose branch is 0 commits ahead of main/master (nothing to lose),
//!   2. reaps the agents *aviary itself spawned* into those removed worktrees,
//!      and — only with `--kill-orphans` — terminates them (group SIGTERM, brief
//!      wait, group SIGKILL).
//!
//! Killing is precise, not a cwd guess. An earlier version scanned every process
//! whose cwd sat under a worktree and would have SIGKILLed unrelated long-lived
//! processes (an MCP server legitimately running there shares that cwd). Now we
//! only ever touch a process when ALL of these hold:
//!   - its pid is in the spawn registry (`.aviary/agents.jsonl` — we launched it),
//!   - its worktree is one we are actually removing, and
//!   - its *current* cwd still sits under that worktree (defends against pid reuse),
//!   - and the operator passed `--kill-orphans` (default: list only).
//!
//! Processes seen in a worktree but absent from the registry are reported and
//! left strictly alone.
//!
//! `--dry-run` lists what *would* be removed/killed without touching anything.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use sysinfo::System;

use crate::registry;

/// Grace between SIGTERM and SIGKILL when reaping orphans. Longer than a trivial
/// pause so an agent caught mid-write (commit, checkpoint) can wind down, but
/// shorter than the interactive `pty::SHUTDOWN_GRACE` (4s) since these agents are
/// already abandoned — nobody is watching them finish.
const ORPHAN_GRACE: Duration = Duration::from_secs(3);
const ORPHAN_POLL: Duration = Duration::from_millis(100);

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

/// A worktree counts as stale only when ALL hold: it lives under the worktrees
/// dir, its branch sits 0 commits ahead of base, AND it has no uncommitted work.
///
/// That last clause is the safety guard. `commits_ahead` is computed from
/// `base..branch` (committed history only), so an agent that wrote a pile of
/// files but never committed them reads as "0 ahead" — and the old logic would
/// `git worktree remove --force` it, destroying the work. `has_local_changes`
/// closes that hole: any uncommitted/untracked output keeps the worktree alive
/// (harvest it first, then clean).
pub fn is_stale(
    wt: &Worktree,
    worktrees_dir: &Path,
    commits_ahead: u32,
    has_local_changes: bool,
) -> bool {
    under_worktrees(&wt.path, worktrees_dir) && commits_ahead == 0 && !has_local_changes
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

/// Does this worktree hold uncommitted work that removal would destroy?
///
/// Runs `git status --porcelain` *inside* the worktree: any tracked modification,
/// staged change, or untracked-but-not-ignored file counts as dirty. Ignored junk
/// (e.g. `target/`) is intentionally excluded — build artifacts must never block a
/// clean — but an agent's unstaged output (a `demo/` it never committed) is exactly
/// what we want to protect, and porcelain surfaces it as `?? demo/`.
fn has_local_changes(wt_path: &Path) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(wt_path)
        .args(["status", "--porcelain"])
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(true) // can't tell -> assume dirty, keep it safe
}

/// Snapshot every live process keyed by pid; the value is its cwd *if readable*.
/// `sysinfo` can't always read another process's cwd on macOS (it returns `None`
/// for plain shells here), so presence-of-key means "alive" and the inner option
/// means "cwd known or not" — the two are tracked separately on purpose.
fn current_procs() -> HashMap<u32, Option<PathBuf>> {
    let me = std::process::id();
    let sys = System::new_all();
    let mut out = HashMap::new();
    for (pid, proc_) in sys.processes() {
        if pid.as_u32() == me {
            continue;
        }
        out.insert(pid.as_u32(), proc_.cwd().map(|c| c.to_path_buf()));
    }
    out
}

/// Live processes whose (readable) cwd sits under `worktrees_dir` — informational.
/// We list these so the operator can see what's parked in the worktrees, but
/// (unlike the old version) we NEVER kill from this list; killing is registry-only.
fn processes_in_worktrees(
    worktrees_dir: &Path,
    procs: &HashMap<u32, Option<PathBuf>>,
) -> Vec<Orphan> {
    let mut out: Vec<Orphan> = procs
        .iter()
        .filter_map(|(pid, cwd)| cwd.as_ref().map(|c| (pid, c)))
        .filter(|(_, cwd)| under_worktrees(cwd, worktrees_dir))
        .map(|(pid, cwd)| Orphan {
            pid: *pid,
            name: String::new(),
            cwd: cwd.clone(),
        })
        .collect();
    out.sort_by_key(|o| o.pid);
    out
}

/// The registry entries we may actually kill. An entry qualifies only when its
/// worktree is being removed AND it is still alive. cwd is a best-effort guard
/// against pid reuse: if the process's current cwd is *readable* it must still sit
/// under that worktree (a wandered/reused pid is rejected); if cwd is unreadable
/// (common on macOS) we trust the registry rather than fail to reap real orphans.
/// MCP-safety does not rely on cwd at all — non-registry pids are never considered.
pub fn kill_targets(
    registry: &[registry::Entry],
    removed: &[Worktree],
    procs: &HashMap<u32, Option<PathBuf>>,
) -> Vec<registry::Entry> {
    registry
        .iter()
        .filter(|e| removed.iter().any(|wt| wt.path == e.worktree))
        .filter(|e| match procs.get(&e.pid) {
            None => false,                                   // not alive
            Some(None) => true,                              // alive, cwd unknown -> trust registry
            Some(Some(cwd)) => cwd.starts_with(&e.worktree), // alive, cwd must confirm
        })
        .cloned()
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

/// Group SIGTERM, brief wait, then group SIGKILL for anything still alive.
/// Each pid is a process-group leader (setsid at spawn, pgid == pid), so signalling
/// the group reaps the agent *and* the subprocess tree it forked.
#[cfg(unix)]
fn kill_targets_now(targets: &[registry::Entry]) {
    use nix::sys::signal::{killpg, Signal};
    use nix::unistd::Pid;

    // Existence probe on the whole GROUP (signal None), not just the leader: the
    // leader (claude) may have exited while grandchildren (node/python) still run
    // under the same pgid — those still need the SIGKILL.
    let group_alive = |pid: u32| -> bool { killpg(Pid::from_raw(pid as i32), None).is_ok() };

    for t in targets {
        if t.pid > 1 {
            let _ = killpg(Pid::from_raw(t.pid as i32), Signal::SIGTERM);
            println!("  SIGTERM -> group {} ({})", t.pid, t.name);
        }
    }
    if targets.is_empty() {
        return;
    }
    let deadline = Instant::now() + ORPHAN_GRACE;
    while Instant::now() < deadline {
        std::thread::sleep(ORPHAN_POLL);
    }
    for t in targets {
        if t.pid > 1 && group_alive(t.pid) {
            let _ = killpg(Pid::from_raw(t.pid as i32), Signal::SIGKILL);
            println!("  SIGKILL -> group {} ({})", t.pid, t.name);
        }
    }
}

#[cfg(not(unix))]
fn kill_targets_now(_targets: &[registry::Entry]) {}

/// Entry point for `aviary clean [--dry-run] [--kill-orphans]`.
pub fn run_clean(args: &[String]) -> crate::Result<()> {
    let dry_run = args.iter().any(|a| a == "--dry-run" || a == "-n");
    let kill = args.iter().any(|a| a == "--kill-orphans");

    let root = repo_root()?;
    let worktrees_dir = root.join(".aviary").join("worktrees");
    let base = crate::worktree::base_branch(&root);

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
        let dirty = has_local_changes(&wt.path);
        // A sleeping agent's conversation is tied to this directory; removing
        // it would leave nothing to wake into.
        let asleep = wt
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| crate::card::is_asleep(&root, name));
        if asleep {
            println!("keep {} (agent is asleep — wake or kill it first)", wt.path.display());
        } else if is_stale(wt, &worktrees_dir, ahead, dirty) {
            stale.push(wt.clone());
        } else if dirty {
            println!(
                "keep {} (uncommitted work — run `aviary harvest` first)",
                wt.path.display()
            );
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

    // Step 2: figure out which processes we may reap. Killable = registry pids
    // (agents WE spawned) whose worktree is stale and whose cwd still confirms it.
    let procs = current_procs();
    let registry = registry::read(&root);
    let targets = kill_targets(&registry, &stale, &procs);

    // Informational: anything else parked in a worktree is reported but never
    // touched (it wasn't spawned by aviary — e.g. an MCP/dev server living there).
    let seen = processes_in_worktrees(&worktrees_dir, &procs);
    let others: Vec<&Orphan> = seen
        .iter()
        .filter(|o| !targets.iter().any(|t| t.pid == o.pid))
        .collect();
    if targets.is_empty() {
        println!("killable agents (registry): none");
    } else {
        println!("killable agents (registry, in a stale worktree):");
        for t in &targets {
            println!("  [kill] pid {} {} ({})", t.pid, t.name, t.worktree.display());
        }
    }
    if !others.is_empty() {
        println!("other processes in worktrees (NOT aviary-spawned, left alone):");
        for o in &others {
            println!("  [skip] pid {} (cwd {})", o.pid, o.cwd.display());
        }
    }

    if dry_run {
        println!(
            "dry-run: would remove {} worktree(s); {} killable agent(s){}.",
            stale.len(),
            targets.len(),
            if targets.is_empty() || kill {
                ""
            } else {
                " (need --kill-orphans)"
            }
        );
        return Ok(());
    }

    // Step 1 (apply): kill registry-confirmed agents FIRST (opt-in). Killing
    // before removing worktrees both (a) shrinks the snapshot→kill gap to near
    // zero so a recycled pid can't slip in, and (b) frees the worktree so its
    // removal is clean (no process still holding the dir).
    if !targets.is_empty() {
        if kill {
            println!("killing agents:");
            kill_targets_now(&targets);
        } else {
            println!(
                "{} agent(s) left running (pass --kill-orphans to terminate).",
                targets.len()
            );
        }
    }

    // Step 2 (apply): remove each stale worktree + its branch, then prune.
    // Track only the worktrees we ACTUALLY removed — a failed removal must not
    // drop its registry entry, or the orphan would become unkillable next run.
    let mut removed_paths: Vec<PathBuf> = Vec::new();
    for wt in &stale {
        let path_str = wt.path.to_string_lossy().to_string();
        if git_ok(&root, &["worktree", "remove", "--force", &path_str]) {
            println!("removed worktree {}", wt.path.display());
            removed_paths.push(wt.path.clone());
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
    if !removed_paths.is_empty() {
        git_ok(&root, &["worktree", "prune"]);
        println!("pruned worktree metadata");
    }

    registry::forget_worktrees(&root, &removed_paths);
    for name in removed_paths.iter().filter_map(|p| p.file_name()?.to_str()) {
        crate::card::remove(&root, name);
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
    fn kill_targets_requires_registry_stale_and_cwd_confirmation() {
        let wt1 = PathBuf::from("/repo/.aviary/worktrees/task-1");
        let removed = vec![Worktree {
            path: wt1.clone(),
            branch: Some("task-1".into()),
        }];
        let registry = vec![
            // our agent, still in its worktree -> killable
            registry::Entry {
                pid: 100,
                name: "task-1".into(),
                worktree: wt1.clone(),
            },
            // our agent, but pid was reused and now lives elsewhere -> NOT killable
            registry::Entry {
                pid: 101,
                name: "task-1b".into(),
                worktree: wt1.clone(),
            },
            // our agent in a worktree we're NOT removing -> NOT killable
            registry::Entry {
                pid: 102,
                name: "other".into(),
                worktree: PathBuf::from("/repo/.aviary/worktrees/keep"),
            },
        ];
        let mut procs: HashMap<u32, Option<PathBuf>> = HashMap::new();
        procs.insert(100, Some(PathBuf::from("/repo/.aviary/worktrees/task-1/src"))); // confirms
        procs.insert(101, Some(PathBuf::from("/somewhere/else"))); // reused pid -> reject
        procs.insert(102, Some(PathBuf::from("/repo/.aviary/worktrees/keep")));
        // An MCP server living in task-1 but NOT in the registry: pid 999 absent
        // from `registry` entirely, so it can never be a target.
        procs.insert(999, Some(PathBuf::from("/repo/.aviary/worktrees/task-1")));

        let targets = kill_targets(&registry, &removed, &procs);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].pid, 100);
    }

    #[test]
    fn kill_targets_trusts_registry_when_cwd_unreadable() {
        // macOS sysinfo often can't read a shell's cwd (None). A live registry
        // agent in a stale worktree must still be reapable in that case.
        let wt = PathBuf::from("/repo/.aviary/worktrees/task-1");
        let removed = vec![Worktree {
            path: wt.clone(),
            branch: Some("task-1".into()),
        }];
        let registry = vec![
            registry::Entry { pid: 100, name: "alive-no-cwd".into(), worktree: wt.clone() },
            registry::Entry { pid: 101, name: "dead".into(), worktree: wt.clone() },
        ];
        let mut procs: HashMap<u32, Option<PathBuf>> = HashMap::new();
        procs.insert(100, None); // alive but cwd unreadable -> trust registry
        // pid 101 absent from procs -> not alive -> not a target
        let targets = kill_targets(&registry, &removed, &procs);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].pid, 100);
    }

    #[test]
    fn is_stale_only_when_under_dir_zero_ahead_and_clean() {
        let dir = Path::new("/repo/.aviary/worktrees");
        let inside = Worktree {
            path: PathBuf::from("/repo/.aviary/worktrees/task-1"),
            branch: Some("task-1".into()),
        };
        let outside = Worktree {
            path: PathBuf::from("/repo"),
            branch: Some("main".into()),
        };
        // under the dir, 0 ahead, clean -> stale
        assert!(is_stale(&inside, dir, 0, false));
        // under the dir, 0 ahead, but uncommitted work -> keep (the safety guard:
        // commits_ahead is blind to it, so this is the only thing saving the work)
        assert!(!is_stale(&inside, dir, 0, true));
        // under the dir but has unmerged commits -> keep
        assert!(!is_stale(&inside, dir, 3, false));
        // not under the dir, even at 0 ahead & clean -> keep
        assert!(!is_stale(&outside, dir, 0, false));
    }
}
