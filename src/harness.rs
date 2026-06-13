//! Per-harness launch quirks.
//!
//! v0.1 uses a plain match (not a `trait Harness`) — the full adapter trait with
//! send_task/next_event/get_state is deferred to v0.4 once we wire the structured
//! control channel (ADR-003). These are the interactive-launch invocations only.

use std::path::Path;

use portable_pty::CommandBuilder;

use crate::config::AgentConfig;

pub fn build_command(agent: &AgentConfig, cwd: &Path) -> CommandBuilder {
    let mut cmd = match agent.harness.as_str() {
        "claude" => {
            // Workers run with acceptEdits (file edits auto-accepted) PLUS an
            // allowlist for the routine dev loop (cargo/git/aviary) so they don't
            // stall on every Bash prompt. Anything OUTSIDE that loop still prompts,
            // which the stall/triage path surfaces back to the orchestrator — i.e.
            // only the genuinely-important decisions escalate to a human.
            //
            // `--allowedTools` is variadic: it greedily consumes following args
            // until the next `--flag`. Putting `--permission-mode` immediately
            // after it stops that consumption, so the trailing positional task
            // prompt isn't swallowed into the tool list.
            let mut c = CommandBuilder::new("claude");
            c.arg("--allowedTools");
            c.arg("Bash(cargo *),Bash(git *),Bash(aviary *)");
            c.arg("--permission-mode");
            c.arg("acceptEdits");
            // v0.4 control channel: inject lifecycle hooks that self-report state
            // onto the bus (`aviary ctl state`), so triage is accurate instead of
            // guessing from 45s of silence. Passed as a --settings JSON string
            // (single-value flag), so no file is written and no trust prompt fires.
            if let Some(json) = state_hooks_settings(&agent.name) {
                c.arg("--settings");
                c.arg(json);
            }
            if let Some(task) = &agent.task {
                c.arg(task);
            }
            c
        }
        "grok" => {
            let mut c = CommandBuilder::new("grok");
            c.arg("--always-approve");
            if let Some(task) = &agent.task {
                c.arg(task);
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

/// Build the `--settings` JSON that wires Claude Code lifecycle hooks to the bus.
///
/// Only the running↔idle *transitions* are hooked (not every tool call) to keep
/// the bus quiet: SessionStart/UserPromptSubmit mean work resumed (running);
/// Notification (permission/attention) and Stop (turn ended, awaiting input) mean
/// the agent now needs you (idle). Finished/Error still come from process exit.
///
/// The hook shells out to this very `aviary` binary (absolute path, so it doesn't
/// depend on PATH); `aviary ctl` resolves the cockpit's control file via git's
/// common dir, so it works from the agent's worktree. Returns `None` if we can't
/// resolve our own executable path (hooks are then simply skipped).
fn state_hooks_settings(agent: &str) -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let exe = exe.to_string_lossy();
    let report = |state: &str| {
        serde_json::json!({
            "hooks": [ {
                "type": "command",
                "command": format!("'{exe}' ctl state --name '{agent}' --state {state}"),
            } ]
        })
    };
    let settings = serde_json::json!({
        "hooks": {
            "SessionStart": [ report("running") ],
            "UserPromptSubmit": [ report("running") ],
            "Notification": [ report("idle") ],
            "Stop": [ report("idle") ],
        }
    });
    Some(settings.to_string())
}
