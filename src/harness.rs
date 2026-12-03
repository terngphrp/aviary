//! Per-harness launch quirks.
//!
//! v0.1 uses a plain match (not a `trait Harness`) — the full adapter trait with
//! send_task/next_event/get_state is deferred to v0.4 once we wire the structured
//! control channel (ADR-003). These are the interactive-launch invocations only.

use std::path::Path;

use portable_pty::CommandBuilder;

use crate::config::AgentConfig;

/// Harnesses aviary knows how to launch. Anything else in `aviary.toml` is run
/// as a bare binary (the operator's choice); over the bus only these are
/// accepted, so a confused agent can't have the cockpit run an arbitrary program.
pub const KNOWN_HARNESSES: [&str; 4] = ["claude", "grok", "kimi", "shell"];

/// How an agent is being started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch<'a> {
    /// First start: hand it its task.
    Fresh,
    /// Pick up where it left off, in the same worktree. Carries the
    /// conversation id when the agent reported one.
    Resume(Option<&'a str>),
}

/// What a resumed agent with no conversation to restore is told instead of its
/// original task — replaying that over half-done work would redo or undo it.
const CONTINUE_PROMPT: &str =
    "You were stopped partway through this task. Look at `git status` and `git diff` \
     to see what is already done, then continue from there.";

pub fn build_command(agent: &AgentConfig, cwd: &Path, launch: Launch) -> CommandBuilder {
    let mut cmd = match agent.harness.as_str() {
        "claude" => {
            // Each worker runs in its own throwaway git worktree, so we let claude
            // run fully unattended: bypassPermissions means no edit / bash / create
            // prompt ever stalls a pane on the routine build-and-preview loop. A
            // human still watches live and can take over, but nothing blocks on a
            // yes/no the way acceptEdits + a narrow allowlist used to (those only
            // covered in-worktree edits and cargo/git/aviary, so preview commands
            // like cp/cat/python3 or writes to /tmp would hang waiting for input).
            // The worktree itself is not a sandbox, so file writes are fenced to
            // it by a PreToolUse hook instead (see `guard.rs`).
            let mut c = CommandBuilder::new("claude");
            c.arg("--permission-mode");
            c.arg("bypassPermissions");
            // v0.4 control channel: inject lifecycle hooks that self-report state
            // onto the bus (`aviary ctl state`), so triage is accurate instead of
            // guessing from 45s of silence. Passed as a --settings JSON string
            // (single-value flag), so no file is written and no trust prompt fires.
            if let Some(json) = claude_settings(&agent.name, cwd) {
                c.arg("--settings");
                c.arg(json);
            }
            match launch {
                Launch::Fresh => {
                    if let Some(task) = &agent.task {
                        c.arg(task);
                    }
                }
                Launch::Resume(Some(session)) => {
                    c.arg("--resume");
                    c.arg(session);
                }
                // No id on record: claude's own "most recent conversation here".
                Launch::Resume(None) => {
                    c.arg("--continue");
                }
            }
            c
        }
        "grok" => {
            let mut c = CommandBuilder::new("grok");
            c.arg("--always-approve");
            match launch {
                Launch::Fresh => {
                    if let Some(task) = &agent.task {
                        c.arg(task);
                    }
                }
                Launch::Resume(_) => {
                    c.arg(CONTINUE_PROMPT);
                }
            }
            c
        }
        "kimi" => {
            // kimi has no prompt arg — the task is typed into its input box and it
            // pauses on a permission prompt (press 2 = approve-for-session). v0.1
            // just launches it; task injection lands with the control channel.
            CommandBuilder::new("kimi")
        }
        "shell" => {
            let prog = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
            let mut c = CommandBuilder::new(prog);
            c.arg("-i");
            c
        }
        other => CommandBuilder::new(other),
    };

    // Propagate the parent env so PATH/HOME/node resolve, then force a
    // true-color-capable TERM (agents probe TERM + COLORTERM).
    for (k, v) in std::env::vars() {
        cmd.env(k, v);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    cmd.cwd(cwd);
    cmd
}

/// Build the `--settings` JSON carrying aviary's hooks for a claude agent.
///
/// State: only the transitions are hooked (not every tool call) to keep the bus
/// quiet. SessionStart/UserPromptSubmit mean work resumed (running). A permission
/// or question dialog means the agent is stuck until you answer (blocked). Stop,
/// or claude's own "waiting for input" nudge, means the turn ended and it's your
/// move (idle). Finished/Error still come from process exit.
///
/// Guard: file-writing tools are checked by `aviary guard` before they run, so
/// writes stay inside `worktree`.
///
/// Session: SessionStart also hands its payload to `aviary ctl session`, which
/// records the conversation id so the agent can be slept and woken into it.
///
/// Cost: claude's status line command receives claude's own running cost;
/// `aviary statusline` forwards it and then runs the operator's usual status
/// line, so the pane still shows what it normally would.
///
/// Hooks shell out to this very `aviary` binary (absolute path, so it doesn't
/// depend on PATH); `aviary ctl` resolves the cockpit's control file via git's
/// common dir, so it works from the agent's worktree. Returns `None` if we can't
/// resolve our own executable path (hooks are then simply skipped).
fn claude_settings(agent: &str, worktree: &Path) -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe = sh_quote(&exe.to_string_lossy());
    let run = |command: String| serde_json::json!([ { "type": "command", "command": command } ]);
    let report = |state: &str| {
        run(format!("{exe} ctl state --name {} --state {state}", sh_quote(agent)))
    };
    let guard = run(format!(
        "{exe} guard --root {}",
        sh_quote(&worktree.to_string_lossy())
    ));

    let name = sh_quote(agent);
    let session = run(format!("{exe} ctl session --name {name}"));
    let settings = serde_json::json!({
        "statusLine": { "type": "command", "command": format!("{exe} statusline --name {name}") },
        "hooks": {
            "SessionStart": [ { "hooks": report("running") }, { "hooks": session } ],
            "UserPromptSubmit": [ { "hooks": report("running") } ],
            "Notification": [
                { "matcher": "permission_prompt|elicitation_dialog", "hooks": report("blocked") },
                { "matcher": "idle_prompt", "hooks": report("idle") },
            ],
            "Stop": [ { "hooks": report("idle") } ],
            // Answering a question dialog doesn't fire UserPromptSubmit, so
            // without this the agent would keep showing blocked while it works.
            "PostToolUse": [ { "matcher": "AskUserQuestion", "hooks": report("running") } ],
            "PreToolUse": [
                { "matcher": crate::guard::WRITE_TOOLS.join("|"), "hooks": guard },
            ],
        }
    });
    Some(settings.to_string())
}

/// Quote a value for the `sh -c` line a hook command runs through. Agent names
/// and paths come from config and `ctl spawn`, so they can't be trusted to be
/// free of quotes or spaces.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(agent: &str, worktree: &str) -> serde_json::Value {
        let json = claude_settings(agent, Path::new(worktree)).expect("own exe path resolves");
        serde_json::from_str(&json).unwrap()
    }

    fn command(group: &serde_json::Value) -> &str {
        group["hooks"][0]["command"].as_str().unwrap()
    }

    #[test]
    fn write_tools_are_guarded_to_the_worktree() {
        let s = settings("alpha", "/repo/.aviary/worktrees/alpha");

        let guard = &s["hooks"]["PreToolUse"][0];

        assert_eq!(guard["matcher"], "Write|Edit|MultiEdit|NotebookEdit");
        assert!(command(guard).ends_with("guard --root '/repo/.aviary/worktrees/alpha'"));
    }

    #[test]
    fn permission_prompts_report_blocked_and_turn_end_reports_idle() {
        let s = settings("alpha", "/wt");

        let notifications = s["hooks"]["Notification"].as_array().unwrap();
        let by_matcher = |m: &str| {
            notifications
                .iter()
                .find(|g| g["matcher"] == m)
                .unwrap_or_else(|| panic!("no Notification group for {m}"))
        };

        assert!(command(by_matcher("permission_prompt|elicitation_dialog")).ends_with("--state blocked"));
        assert!(command(by_matcher("idle_prompt")).ends_with("--state idle"));
        assert!(command(&s["hooks"]["Stop"][0]).ends_with("--state idle"));
    }

    #[test]
    fn session_and_cost_are_reported_through_aviary() {
        let s = settings("alpha", "/wt");

        let on_start: Vec<&str> = s["hooks"]["SessionStart"].as_array().unwrap().iter().map(command).collect();

        assert!(on_start.iter().any(|c| c.ends_with("ctl session --name 'alpha'")), "{on_start:?}");
        assert!(s["statusLine"]["command"].as_str().unwrap().ends_with("statusline --name 'alpha'"));
    }

    fn args(agent: &AgentConfig, launch: Launch) -> Vec<String> {
        build_command(agent, Path::new("/wt"), launch)
            .get_argv()
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn agent(harness: &str) -> AgentConfig {
        AgentConfig {
            name: "alpha".into(),
            harness: harness.into(),
            description: None,
            task: Some("build the thing".into()),
            repo: "/repo".into(),
            check: None,
        }
    }

    #[test]
    fn a_fresh_claude_gets_its_task_and_a_resumed_one_gets_its_conversation() {
        let fresh = args(&agent("claude"), Launch::Fresh);
        let resumed = args(&agent("claude"), Launch::Resume(Some("abc-123")));
        let unknown = args(&agent("claude"), Launch::Resume(None));

        assert_eq!(fresh.last().unwrap(), "build the thing");
        assert_eq!(&resumed[resumed.len() - 2..], ["--resume", "abc-123"]);
        assert!(!resumed.contains(&"build the thing".to_string()), "task must not be replayed");
        assert_eq!(unknown.last().unwrap(), "--continue");
        // the fence and the hooks come back with it
        assert!(resumed.contains(&"bypassPermissions".to_string()) && resumed.contains(&"--settings".to_string()));
    }

    #[test]
    fn a_resumed_grok_is_told_to_continue_rather_than_start_over() {
        let resumed = args(&agent("grok"), Launch::Resume(None));

        assert!(resumed.last().unwrap().contains("continue from there"));
        assert!(!resumed.contains(&"build the thing".to_string()));
    }

    #[test]
    fn a_quote_in_the_agent_name_cannot_break_out_of_the_hook_command() {
        let s = settings("it's; rm -rf ~", "/wt");

        let cmd = command(&s["hooks"]["Stop"][0]);

        assert!(cmd.contains(r"--name 'it'\''s; rm -rf ~'"), "{cmd}");
    }
}
