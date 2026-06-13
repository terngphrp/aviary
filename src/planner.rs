//! Decompose a high-level instruction into independent parallel sub-tasks by
//! asking claude headlessly. Each task becomes an agent in its own pane.

use std::{
    io::{self, Write},
    path::Path,
    process::Command,
};

use serde::Deserialize;

/// Safety cap on interview length so it always terminates.
const MAX_ROUNDS: usize = 10;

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

// ---- clarify-before-decompose: interview the user, then plan ----------------

const INTERVIEW_PROMPT: &str = "\
You are the planning interviewer for a parallel-dev cockpit. Reach SHARED \
UNDERSTANDING of what to build BEFORE any code is written, then output a task breakdown.

Rules:
- EXPLORE THE CODEBASE FIRST — you have read tools (Read/Grep/Glob/cat/ls/rg/find). \
Anything you can answer by reading the code, find it yourself; do NOT ask the user that.
- Ask the user ONE question at a time, only about genuine decisions you cannot resolve \
from the code (scope, priorities, tradeoffs, ambiguous requirements). Always include your \
recommended answer with a one-line why.
- When you understand enough, output the final breakdown: 2 to 6 INDEPENDENT sub-tasks, \
each owning a different file/area so parallel agents won't collide.

Output ONLY one JSON object (no prose, no markdown fences), either:
  {\"action\":\"ask\",\"question\":\"<one question>\",\"recommendation\":\"<recommended answer + why>\"}
  {\"action\":\"plan\",\"tasks\":[{\"name\":\"<kebab>\",\"description\":\"<one line>\",\"task\":\"<full self-contained instruction incl. files to own>\"}]}

Conversation so far:
";

/// One step of the interview: either ask the user something, or hand back the plan.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum PlannerStep {
    Ask {
        question: String,
        #[serde(default)]
        recommendation: Option<String>,
    },
    Plan {
        tasks: Vec<PlannedTask>,
    },
}

/// Parse one interview response (same envelope/fence handling as `parse_tasks`).
pub fn parse_step(stdout: &str) -> crate::Result<PlannerStep> {
    let inner = extract_result_text(stdout).unwrap_or_else(|| stdout.to_string());
    let json = strip_fences(inner.trim());
    serde_json::from_str(json)
        .map_err(|e| format!("could not parse planner step: {e}\n---\n{json}\n---").into())
}

/// Run one interview round: feed the transcript to claude (with read tools so it
/// can explore the repo) and parse its next step.
fn interview_round(repo: &Path, transcript: &str) -> crate::Result<PlannerStep> {
    let prompt = format!("{INTERVIEW_PROMPT}{transcript}");
    let out = Command::new("claude")
        .current_dir(repo)
        .arg("-p")
        .arg(&prompt)
        .arg("--allowedTools")
        .arg("Read,Grep,Glob,Bash(cat *),Bash(ls *),Bash(rg *),Bash(find *),Bash(git log *),Bash(git diff *)")
        .arg("--output-format")
        .arg("json")
        .output()
        .map_err(|e| format!("run claude interviewer: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "claude interviewer failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )
        .into());
    }
    parse_step(&String::from_utf8_lossy(&out.stdout))
}

/// Interview the user about `work` (exploring `repo` as needed), one question at a
/// time with recommendations, until claude has enough to produce the task breakdown.
/// Reads answers from stdin; an empty answer (or EOF) means "use your recommendation".
pub fn clarify_and_plan(work: &str, repo: &Path) -> crate::Result<Vec<PlannedTask>> {
    eprintln!("🪶 clarifying before planning (claude is reading the codebase)…");
    eprintln!("   answer each question; press Enter alone to accept the recommendation.\n");
    let mut transcript = format!("GOAL: {work}\n");
    let stdin = io::stdin();

    for round in 0..MAX_ROUNDS {
        // On the last allowed round, force a plan instead of another question.
        if round == MAX_ROUNDS - 1 {
            transcript.push_str("\n(Stop asking — output the {\"action\":\"plan\"} JSON now.)\n");
        }
        match interview_round(repo, &transcript)? {
            PlannerStep::Plan { tasks } => {
                if tasks.is_empty() {
                    return Err("interviewer returned no tasks".into());
                }
                eprintln!("\n🪶 planned {} task(s).", tasks.len());
                return Ok(tasks);
            }
            PlannerStep::Ask {
                question,
                recommendation,
            } => {
                eprintln!("❓ {question}");
                if let Some(r) = &recommendation {
                    eprintln!("   ↳ recommend: {r}");
                }
                eprint!("> ");
                let _ = io::stderr().flush();
                let mut answer = String::new();
                let n = stdin.read_line(&mut answer).unwrap_or(0);
                let answer = answer.trim();
                let recorded = if n == 0 || answer.is_empty() {
                    recommendation
                        .map(|r| format!("(accept recommendation: {r})"))
                        .unwrap_or_else(|| "(no preference — use your best judgement)".to_string())
                } else {
                    answer.to_string()
                };
                transcript.push_str(&format!("\nQ: {question}\nA: {recorded}\n"));
                eprintln!();
            }
        }
    }
    Err("interview did not converge on a plan".into())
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
    fn parses_interview_steps() {
        // an "ask" with the claude json envelope
        let ask = r#"{"result":"{\"action\":\"ask\",\"question\":\"Use Postgres or SQLite?\",\"recommendation\":\"SQLite — single-user, zero ops\"}"}"#;
        match parse_step(ask).unwrap() {
            PlannerStep::Ask { question, recommendation } => {
                assert!(question.contains("Postgres"));
                assert_eq!(recommendation.as_deref(), Some("SQLite — single-user, zero ops"));
            }
            _ => panic!("expected ask"),
        }
        // a "plan" as a bare object
        let plan = r#"{"action":"plan","tasks":[{"name":"a","description":"da","task":"ta"}]}"#;
        match parse_step(plan).unwrap() {
            PlannerStep::Plan { tasks } => assert_eq!(tasks.len(), 1),
            _ => panic!("expected plan"),
        }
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
