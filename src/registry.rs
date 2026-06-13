//! Tracks the PIDs aviary actually spawns, so `aviary clean` can reap orphaned
//! agents *precisely* instead of guessing from cwd.
//!
//! cwd is a treacherous signal: a long-lived process that legitimately lives in
//! a worktree (an MCP server, a dev server) shares the same cwd as a throwaway
//! agent, so killing "everything whose cwd is in a worktree" can nuke unrelated
//! infrastructure. The registry records exactly which PIDs *we* launched; clean
//! only ever considers those, and still cross-checks cwd before killing.

use std::{
    fs::OpenOptions,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

/// One spawned agent: its pid (== process-group leader, thanks to setsid), the
/// agent name, and the worktree it runs in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    pub pid: u32,
    pub name: String,
    pub worktree: PathBuf,
}

/// Where the registry lives, relative to the project root that holds `.aviary/`.
pub fn path(base: &Path) -> PathBuf {
    base.join(".aviary").join("agents.jsonl")
}

/// Append a spawned-agent record. Best-effort: a failure here must never break
/// spawning, so errors are swallowed (cleanup degrades, it doesn't crash).
pub fn record(base: &Path, entry: &Entry) {
    let p = path(base);
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(line) = serde_json::to_string(entry) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
            let _ = writeln!(f, "{line}");
        }
    }
}

/// Read all recorded entries (ignoring malformed lines).
pub fn read(base: &Path) -> Vec<Entry> {
    std::fs::read_to_string(path(base))
        .map(|txt| parse(&txt))
        .unwrap_or_default()
}

/// Parse the JSONL body into entries, skipping blank/malformed lines.
pub fn parse(txt: &str) -> Vec<Entry> {
    txt.lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str::<Entry>(l).ok())
        .collect()
}

/// Rewrite the registry, dropping every entry whose worktree is in `removed`.
/// Called after `aviary clean` reaps those worktrees so the file doesn't grow
/// unbounded and never points at gone worktrees.
pub fn forget_worktrees(base: &Path, removed: &[PathBuf]) {
    let kept: Vec<Entry> = read(base)
        .into_iter()
        .filter(|e| !removed.iter().any(|w| &e.worktree == w))
        .collect();
    let body: String = kept
        .iter()
        .filter_map(|e| serde_json::to_string(e).ok())
        .map(|s| s + "\n")
        .collect();
    let _ = std::fs::write(path(base), body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_skips_blank_and_malformed() {
        let txt = "\
{\"pid\":101,\"name\":\"a\",\"worktree\":\"/r/.aviary/worktrees/a\"}

not json
{\"pid\":102,\"name\":\"b\",\"worktree\":\"/r/.aviary/worktrees/b\"}
";
        let got = parse(txt);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].pid, 101);
        assert_eq!(got[1].name, "b");
    }
}
