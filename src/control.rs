//! Inbound control channel: `.aviary/control.jsonl`.
//!
//! Any process (a worker agent via `aviary ctl ...`, the orchestrator, or you
//! from another shell) appends one JSON command per line. The running cockpit
//! tails the file and applies commands live. This is the seed of the fleet bus —
//! `send`/`broadcast` make aviary a router between agents.

use std::{
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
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
    /// Self-report state: running | blocked | idle | quiet | done | error
    /// (overrides the silence heuristic).
    State { name: String, state: String },
    /// Stop an agent and drop its pane.
    Kill { name: String },
    /// Which conversation an agent is in (from its SessionStart hook), so it
    /// can be slept and woken into the same one.
    Session { name: String, session_id: String },
    /// Running cost of one conversation, as claude itself reports it.
    Cost {
        name: String,
        session_id: String,
        usd: f64,
    },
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
/// Unparseable / blank lines are skipped here (this is a display-only history).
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

/// One line read off the bus: a command, or a line we couldn't understand.
/// Invalid lines are surfaced (not dropped) so a typo'd `ctl` shows up in the
/// bus log instead of vanishing.
#[derive(Debug, Clone)]
pub enum Inbound {
    Command(Command),
    Invalid(String),
}

/// Tails the control file, yielding newly-appended commands each poll.
pub struct ControlTail {
    reader: BufReader<File>,
}

impl ControlTail {
    /// Start tailing from the current end of the file. `control.jsonl` is never
    /// truncated, so reading from the top would replay the previous session's
    /// spawns and kills into this one.
    pub fn open(base: &Path) -> crate::Result<ControlTail> {
        let path = control_path(base);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        OpenOptions::new().create(true).append(true).open(&path)?;
        let mut file = File::open(&path)?;
        file.seek(SeekFrom::End(0))?;
        Ok(ControlTail {
            reader: BufReader::new(file),
        })
    }

    /// Return everything appended since the last poll.
    pub fn poll(&mut self) -> Vec<Inbound> {
        let mut out = Vec::new();
        loop {
            let mut line = String::new();
            match self.reader.read_line(&mut line) {
                Ok(0) => break, // EOF — caught up
                Ok(n) if !line.ends_with('\n') => {
                    // Partial line: rewind so the next poll re-reads it whole.
                    let _ = self.reader.seek_relative(-(n as i64));
                    break;
                }
                Ok(_) => {
                    let t = line.trim();
                    if t.is_empty() {
                        continue;
                    }
                    out.push(match serde_json::from_str::<Command>(t) {
                        Ok(cmd) => Inbound::Command(cmd),
                        Err(_) => Inbound::Invalid(t.to_string()),
                    });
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
            r#"{"cmd":"session","name":"alpha","session_id":"abc-123"}"#,
            r#"{"cmd":"cost","name":"alpha","session_id":"abc-123","usd":1.25}"#,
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
    fn open_skips_commands_left_by_a_previous_session() {
        let dir = std::env::temp_dir().join(format!("aviary-ctl-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        append(&dir, r#"{"cmd":"kill","name":"old"}"#).unwrap();
        append(&dir, r#"{"cmd":"spawn","name":"stale"}"#).unwrap();

        let mut tail = ControlTail::open(&dir).unwrap();
        assert!(tail.poll().is_empty(), "old session's commands must not replay");

        append(&dir, r#"{"cmd":"note","name":"a","description":"fresh"}"#).unwrap();
        let got = tail.poll();
        assert_eq!(got.len(), 1);
        assert!(matches!(&got[0], Inbound::Command(Command::Note { name, .. }) if name == "a"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_reports_unparseable_lines_instead_of_dropping_them() {
        let dir = std::env::temp_dir().join(format!("aviary-ctl-invalid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut tail = ControlTail::open(&dir).unwrap();

        append(&dir, "not json").unwrap();
        append(&dir, r#"{"cmd":"kill","name":"x"}"#).unwrap();

        let got = tail.poll();
        assert_eq!(got.len(), 2);
        assert!(matches!(&got[0], Inbound::Invalid(line) if line == "not json"));
        assert!(matches!(&got[1], Inbound::Command(Command::Kill { .. })));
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
