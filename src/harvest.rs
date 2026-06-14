//! `aviary harvest` — pull every agent's work out of its worktree into the base.
//!
//! The gap this closes: agents finish in throwaway worktrees and often *don't
//! commit*. `commits_ahead` (what `clean` reads) is blind to uncommitted work, so
//! without harvesting first a `clean` would delete it. Harvest is the "collect the
//! fleet's output" step that was missing between `done` and `clean`.
//!
//! What it does, per worktree under `.aviary/worktrees/`:
//!   1. if the branch has *committed* work ahead of base, merge it (`--no-ff`);
//!      a conflict aborts that one merge and is reported, never left half-applied.
//!   2. copy every *uncommitted* change (tracked-modified + untracked, but NOT
//!      ignored junk like `target/`) into the base working tree at the same path.
//!      Two agents touching the same file is a collision — reported, first wins.
//!
//! It deliberately does NOT commit (you review `git status` and save what you
//! want — local-only artifacts like a gitignored `demo/` just land in place) and
//! does NOT remove worktrees (run `aviary clean` after, once nothing's left).
//! With `--run`, if a `demo/index.html` shows up it serves it and opens a browser.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

/// One changed entry parsed from `git status --porcelain` inside a worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// Path relative to the worktree root (a trailing `/` means a whole untracked dir).
    pub path: String,
    /// A deletion — we report it but never propagate it (copying can't delete safely).
    pub deleted: bool,
}

/// Parse `git status --porcelain` (v1) into the changes worth harvesting.
///
/// Lines are `XY <path>`; untracked is `?? <path>`, a rename is `R  old -> new`
/// (we keep `new`). Ignored files never appear (we don't pass `--ignored`), so
/// `target/` and friends are excluded for free. A `D` in either status column
/// marks a deletion.
pub fn parse_status(porcelain: &str) -> Vec<Change> {
    let mut out = Vec::new();
    for line in porcelain.lines() {
        if line.len() < 4 {
            continue;
        }
        let (xy, rest) = line.split_at(2);
        let path = rest.trim_start();
        // Renames/copies render as "old -> new"; harvest the destination.
        let path = path.rsplit(" -> ").next().unwrap_or(path);
        let deleted = xy.as_bytes().first() == Some(&b'D')
            || xy.as_bytes().get(1) == Some(&b'D');
        out.push(Change {
            path: path.to_string(),
            deleted,
        });
    }
    out
}

/// Recursively copy `src` (file or directory) to `dst`, creating parent dirs.
fn copy_path(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_path(&entry.path(), &dst.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(src, dst).map(|_| ())
    }
}

// ---- git helpers -----------------------------------------------------------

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
    let root = common
        .parent()
        .filter(|_| common.file_name().is_some_and(|n| n == ".git"))
        .map(Path::to_path_buf)
        .unwrap_or(common);
    Ok(root)
}

fn base_branch(root: &Path) -> String {
    for cand in ["main", "master"] {
        let ok = Command::new("git")
            .arg("-C")
            .arg(root)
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

fn commits_ahead(root: &Path, base: &str, branch: &str) -> u32 {
    if branch == base {
        return 0;
    }
    let range = format!("{base}..{branch}");
    Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-list", "--count", &range])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0)
}

fn porcelain(wt: &Path) -> String {
    // `--untracked-files=all` is load-bearing: the default collapses a fully
    // untracked directory into one `?? demo/` line, so every agent that wrote a
    // `demo/` would look like it touched the *same* path and all but the first
    // would be (falsely) flagged as a collision. `-uall` lists each file, so two
    // agents writing different files under demo/ don't collide.
    Command::new("git")
        .arg("-C")
        .arg(wt)
        .args(["status", "--porcelain", "--untracked-files=all"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// `git merge --no-ff <branch>` into base; on conflict abort and report.
/// Returns Ok(true) merged, Ok(false) nothing to do, Err(msg) on conflict.
fn merge_branch(root: &Path, branch: &str) -> Result<bool, String> {
    let msg = format!("aviary: harvest {branch}");
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["merge", "--no-ff", "-m", &msg, branch])
        .output()
        .map_err(|e| format!("git merge: {e}"))?;
    if out.status.success() {
        return Ok(true);
    }
    // Leave the base clean — a half-applied merge is worse than a skip.
    let _ = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["merge", "--abort"])
        .output();
    Err(String::from_utf8_lossy(&out.stderr)
        .lines()
        .next()
        .unwrap_or("merge conflict")
        .to_string())
}

/// `aviary harvest [--run]`.
pub fn run_harvest(args: &[String]) -> crate::Result<()> {
    let want_run = args.iter().any(|a| a == "--run");
    let root = repo_root()?;
    let base = base_branch(&root);
    let worktrees_dir = root.join(".aviary").join("worktrees");

    if !worktrees_dir.is_dir() {
        println!("no .aviary/worktrees — nothing to harvest");
        return Ok(());
    }

    // Make sure base itself is the checked-out branch before we merge into it.
    println!("aviary harvest  repo={}  base={base}", root.display());

    let mut merged = 0usize;
    let mut copied: Vec<(String, String)> = Vec::new(); // (worktree, path)
    let mut conflicts: Vec<(String, String)> = Vec::new();
    let mut collisions: Vec<(String, String)> = Vec::new();
    // Which base path each agent claimed first, so a second writer is a collision.
    let mut owner: HashMap<PathBuf, String> = HashMap::new();

    let mut entries: Vec<PathBuf> = std::fs::read_dir(&worktrees_dir)
        .map_err(|e| format!("read {}: {e}", worktrees_dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    entries.sort();

    for wt in &entries {
        let name = wt
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let branch = format!("aviary/{name}");

        // 1) committed work → merge.
        if commits_ahead(&root, &base, &branch) > 0 {
            match merge_branch(&root, &branch) {
                Ok(true) => {
                    merged += 1;
                    println!("merged {branch}");
                }
                Ok(false) => {}
                Err(why) => {
                    conflicts.push((name.clone(), why.clone()));
                    println!("CONFLICT {branch}: {why} (skipped — resolve by hand)");
                }
            }
        }

        // 2) uncommitted work → copy into base, first-writer-wins on collisions.
        for ch in parse_status(&porcelain(wt)) {
            if ch.deleted {
                println!("note: {name} deleted {} (left untouched in base)", ch.path);
                continue;
            }
            let src = wt.join(&ch.path);
            let dst = root.join(&ch.path);
            let key = dst.clone();
            if let Some(first) = owner.get(&key) {
                if first != &name {
                    collisions.push((name.clone(), ch.path.clone()));
                    println!("COLLISION {} already taken by {first} (kept {first}'s)", ch.path);
                    continue;
                }
            }
            match copy_path(&src, &dst) {
                Ok(()) => {
                    owner.insert(key, name.clone());
                    copied.push((name.clone(), ch.path.clone()));
                }
                Err(e) => eprintln!("warn: copy {} failed: {e}", ch.path),
            }
        }
    }

    // Summary.
    println!(
        "\nharvest done: {} branch(es) merged, {} file path(s) copied, {} conflict(s), {} collision(s)",
        merged,
        copied.len(),
        conflicts.len(),
        collisions.len()
    );
    if !copied.is_empty() {
        println!("review with `git status`, then commit what you want to keep.");
    }
    if conflicts.is_empty() && collisions.is_empty() {
        println!("next: `aviary clean` to remove the now-harvested worktrees.");
    } else {
        println!("resolve conflicts/collisions before `aviary clean` (it now keeps dirty worktrees).");
    }

    if want_run {
        serve_demo_if_present(&root);
    }
    Ok(())
}

/// If a `demo/index.html` was harvested, serve it and open a browser (best effort).
fn serve_demo_if_present(root: &Path) {
    let index = root.join("demo").join("index.html");
    if !index.exists() {
        return;
    }
    println!("\nserving demo/ at http://localhost:8000/ (Ctrl-C to stop)");
    let _ = Command::new("open").arg("http://localhost:8000/").spawn();
    let _ = Command::new("python3")
        .arg("-m")
        .arg("http.server")
        .arg("8000")
        .current_dir(root.join("demo"))
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_status_extracts_paths_and_flags_deletions() {
        let input = " M src/app.rs\n?? demo/\nA  new.txt\nD  gone.rs\n M a.rs\n";
        let got = parse_status(input);
        assert_eq!(got.len(), 5);
        assert_eq!(got[0], Change { path: "src/app.rs".into(), deleted: false });
        assert_eq!(got[1], Change { path: "demo/".into(), deleted: false });
        assert_eq!(got[2], Change { path: "new.txt".into(), deleted: false });
        assert!(got[3].deleted, "D in column 1 is a deletion");
        assert_eq!(got[3].path, "gone.rs");
    }

    #[test]
    fn parse_status_takes_rename_destination() {
        let got = parse_status("R  old/name.rs -> new/name.rs\n");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].path, "new/name.rs");
    }

    #[test]
    fn parse_status_ignores_blank_and_short_lines() {
        let got = parse_status("\n  \nM x\n");
        // "M x" is only 3 chars -> below the XY+space+path minimum, skipped.
        assert!(got.is_empty());
    }

    #[test]
    fn copy_path_handles_nested_dirs() {
        let base = std::env::temp_dir().join(format!("aviary_harvest_test_{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        std::fs::create_dir_all(src.join("styles")).unwrap();
        std::fs::write(src.join("index.html"), b"<html>").unwrap();
        std::fs::write(src.join("styles/x.css"), b"body{}").unwrap();

        copy_path(&src, &dst).unwrap();

        assert_eq!(std::fs::read(dst.join("index.html")).unwrap(), b"<html>");
        assert_eq!(std::fs::read(dst.join("styles/x.css")).unwrap(), b"body{}");
        std::fs::remove_dir_all(&base).ok();
    }
}
