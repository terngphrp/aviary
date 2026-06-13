//! Decompose a high-level instruction into independent parallel sub-tasks by
//! asking claude headlessly. Each task becomes an agent in its own pane.

use std::{path::Path, process::Command};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct PlannedTask {
    pub name: String,
    pub description: String,
    pub task: String,
    /// Optional per-task harness override (claude/grok/kimi/shell). When absent,
    /// `aviary plan` falls back to the global `--harness` (default `claude`).
    #[serde(default)]
    pub harness: Option<String>,
}

const PROMPT: &str = "\
You are the task decomposer for a parallel-dev cockpit. Split the work below into \
2 to 6 INDEPENDENT sub-tasks that can run in parallel WITHOUT conflicting — each \
should own a different file/area so separate agents won't step on each other.

Output ONLY a JSON array (no prose, no markdown fences). Each element:
  {\"name\": \"<short-kebab-slug>\", \"description\": \"<one short line: what this agent does>\", \"task\": \"<full self-contained instruction for the agent, incl. which files/areas to touch>\"}

Work:
";

/// Run claude headlessly to decompose `work` (executed inside `repo`).
pub fn plan(work: &str, repo: &Path) -> crate::Result<Vec<PlannedTask>> {
    let prompt = format!("{PROMPT}{work}\n");
    let out = Command::new("claude")
        .current_dir(repo)
        .arg("-p")
        .arg(&prompt)
        .arg("--output-format")
        .arg("json")
        .output()
        .map_err(|e| format!("run claude planner: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "claude planner failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    parse_tasks(&String::from_utf8_lossy(&out.stdout))
}

/// Parse claude's stdout into tasks. Handles the `--output-format json` envelope
/// (`{"result": "..."}`) and ```json fences, then expects a JSON array.
pub fn parse_tasks(stdout: &str) -> crate::Result<Vec<PlannedTask>> {
    let inner = extract_result_text(stdout).unwrap_or_else(|| stdout.to_string());
    let json = strip_fences(inner.trim());
    let tasks: Vec<PlannedTask> = serde_json::from_str(json).map_err(|e| {
        format!("could not parse planner output as a task array: {e}\n---\n{json}\n---")
    })?;
    if tasks.is_empty() {
        return Err("planner returned no tasks".into());
    }
    Ok(tasks)
}

/// If stdout is claude's JSON envelope, pull out the `.result` text.
fn extract_result_text(stdout: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(stdout.trim()).ok()?;
    v.get("result")?.as_str().map(|s| s.to_string())
}

fn strip_fences(s: &str) -> &str {
    let s = s.trim();
    let s = s
        .strip_prefix("```json")
        .or_else(|| s.strip_prefix("```"))
        .unwrap_or(s);
    s.strip_suffix("```").unwrap_or(s).trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bare_array() {
        let raw = r#"[{"name":"a","description":"do a","task":"work on a"}]"#;
        let t = parse_tasks(raw).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].name, "a");
    }

    #[test]
    fn parses_claude_envelope_with_fences() {
        let raw = r#"{"type":"result","result":"```json\n[{\"name\":\"x\",\"description\":\"dx\",\"task\":\"tx\"},{\"name\":\"y\",\"description\":\"dy\",\"task\":\"ty\"}]\n```"}"#;
        let t = parse_tasks(raw).unwrap();
        assert_eq!(t.len(), 2);
        assert_eq!(t[1].description, "dy");
    }

    #[test]
    fn empty_is_error() {
        assert!(parse_tasks("[]").is_err());
        assert!(parse_tasks("not json").is_err());
    }

    #[test]
    fn harness_is_optional_per_task() {
        let raw = r#"[
            {"name":"a","description":"da","task":"ta","harness":"shell"},
            {"name":"b","description":"db","task":"tb"}
        ]"#;
        let t = parse_tasks(raw).unwrap();
        assert_eq!(t[0].harness.as_deref(), Some("shell"));
        assert_eq!(t[1].harness, None);
    }
}
