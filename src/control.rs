//! Inbound control channel: `.aviary/control.jsonl`.
//!
//! Any process (a worker agent via `aviary ctl ...`, the orchestrator, or you
//! from another shell) appends one JSON command per line. The running cockpit
//! tails the file and applies commands live. This is the seed of the fleet bus —
//! `send`/`broadcast` make aviary a router between agents.

use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "cmd", rename_all = "lowercase")]
pub enum Command {
    /// Add a new agent (pane) live.
    Spawn {
        name: String,
        #[serde(default)]
        harness: Option<String>,
        #[serde(default)]
        task: Option<String>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        fleet: Option<String>,
        #[serde(default)]
        repo: Option<String>,
    },
    /// Send a line (+CR) to one agent.
    Send { to: String, text: String },
    /// Send a line (+CR) to several agents (or all).
    Broadcast {
        #[serde(default)]
        to: Vec<String>,
        #[serde(default)]
        all: bool,
        text: String,
    },
    /// Update what an agent says it's doing (shown in the sidebar).
    Note { name: String, description: String },
    /// Self-report state: running | idle | done | error  (overrides the heuristic).
    State { name: String, state: String },
    /// Stop an agent and drop its pane.
    Kill { name: String },
}

pub fn control_path(base: &Path) -> PathBuf {
    base.join(".aviary/control.jsonl")
}

/// Append one command as a JSON line (used by `aviary ctl`).
pub fn append(base: &Path, json_line: &str) -> crate::Result<()> {
    let path = control_path(base);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
    writeln!(f, "{}", json_line.trim())?;
    Ok(())
}

/// Read side of the bus: parse the last `n` commands in `control.jsonl`.
///
/// Used by the cockpit to render a glanceable bus event-log. The file is small
/// (fleet traffic, not a firehose) so we read it whole and keep the tail.
/// Unparseable / blank lines are skipped, mirroring `ControlTail::poll`.
pub fn read_recent(base: &Path, n: usize) -> Vec<Command> {
    let path = control_path(base);
    let Ok(file) = File::open(&path) else {
        return Vec::new();
    };
    let mut all = Vec::new();
    for line in BufReader::new(file).lines() {
        let Ok(line) = line else { break };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(cmd) = serde_json::from_str::<Command>(t) {
            all.push(cmd);
        }
    }
    let start = all.len().saturating_sub(n);
    all.split_off(start)
}

/// Tails the control file, yielding newly-appended commands each poll.
pub struct ControlTail {
    reader: BufReader<File>,
}

impl ControlTail {
    pub fn open(base: &Path) -> crate::Result<ControlTail> {
        let path = control_path(base);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Create if missing, then read from the start (a fresh session starts empty).
        OpenOptions::new().create(true).append(true).open(&path)?;
        let file = File::open(&path)?;
        Ok(ControlTail {
            reader: BufReader::new(file),
        })
    }

    /// Parse and return commands appended since the last poll. Unparseable lines
    /// are skipped (the bus is best-effort).
    pub fn poll(&mut self) -> Vec<Command> {
        let mut out = Vec::new();
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => break,                       // EOF — caught up
                Ok(_) if !line.ends_with('\n') => break, // partial line, wait for the rest
                Ok(_) => {
                    let t = line.trim();
                    if t.is_empty() {
                        continue;
                    }
                    if let Ok(cmd) = serde_json::from_str::<Command>(t) {
                        out.push(cmd);
                    }
                }
                Err(_) => break,
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_command() {
        let lines = [
            r#"{"cmd":"spawn","name":"helper","harness":"claude","task":"t","description":"d","fleet":"f"}"#,
            r#"{"cmd":"send","to":"alpha","text":"git status"}"#,
            r#"{"cmd":"broadcast","all":true,"text":"rebase"}"#,
            r#"{"cmd":"broadcast","to":["a","b"],"text":"x"}"#,
            r#"{"cmd":"note","name":"alpha","description":"working"}"#,
            r#"{"cmd":"state","name":"alpha","state":"done"}"#,
            r#"{"cmd":"kill","name":"beta"}"#,
        ];
        for l in lines {
            serde_json::from_str::<Command>(l).unwrap_or_else(|e| panic!("{l}: {e}"));
        }
    }

    #[test]
    fn read_recent_tails_last_n() {
        let dir = std::env::temp_dir().join(format!("aviary-ctl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for i in 0..5 {
            append(&dir, &format!(r#"{{"cmd":"send","to":"a","text":"line {i}"}}"#)).unwrap();
        }
        // a blank and a garbage line are skipped, not counted
        append(&dir, "").unwrap();
        append(&dir, "not json").unwrap();

        let recent = read_recent(&dir, 2);
        assert_eq!(recent.len(), 2);
        match &recent[1] {
            Command::Send { text, .. } => assert_eq!(text, "line 4"),
            _ => panic!("wrong variant"),
        }

        assert!(read_recent(&dir.join("missing"), 5).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawn_defaults() {
        let c: Command = serde_json::from_str(r#"{"cmd":"spawn","name":"x"}"#).unwrap();
        match c {
            Command::Spawn { name, harness, .. } => {
                assert_eq!(name, "x");
                assert!(harness.is_none());
            }
            _ => panic!("wrong variant"),
        }
    }
}
