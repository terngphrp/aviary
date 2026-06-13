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
            // claude takes the prompt as a positional arg + auto-accept edits.
            let mut c = CommandBuilder::new("claude");
            c.arg("--permission-mode");
            c.arg("acceptEdits");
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
