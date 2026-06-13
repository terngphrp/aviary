//! Application state: a fleet of agents, which one is focused, and zoom mode.

use std::path::{Path, PathBuf};

use crate::{config::Config, harness, pty::PtySession, worktree};

pub struct AgentRuntime {
    pub name: String,
    pub harness: String,
    pub worktree: PathBuf,
    pub session: PtySession,
    /// Current PTY size; resized lazily when this agent becomes the focused pane.
    pub size: (u16, u16),
}

impl AgentRuntime {
    pub fn status(&self) -> &'static str {
        if self.session.is_done() {
            "exited"
        } else {
            "running"
        }
    }
}

pub struct App {
    pub agents: Vec<AgentRuntime>,
    pub focused: usize,
    pub zoomed: bool,
}

impl App {
    /// Launch every configured agent in its own worktree + PTY.
    /// `spawn_cols/rows` is the initial PTY size (the focused pane is resized to
    /// fit on the first frame anyway).
    pub fn launch(cfg: &Config, base: &Path, spawn_cols: u16, spawn_rows: u16) -> crate::Result<App> {
        let mut agents = Vec::new();
        for a in &cfg.agents {
            let dest = base.join(".aviary/worktrees").join(&a.name);
            let branch = format!("aviary/{}", a.name);
            let repo = Path::new(&a.repo);
            let wt = worktree::ensure(repo, &branch, &dest)
                .map_err(|e| format!("agent '{}': {e}", a.name))?;

            let cmd = harness::build_command(a, &wt);
            let session = PtySession::spawn(cmd, spawn_cols, spawn_rows)
                .map_err(|e| format!("agent '{}': {e}", a.name))?;

            agents.push(AgentRuntime {
                name: a.name.clone(),
                harness: a.harness.clone(),
                worktree: wt,
                session,
                size: (spawn_cols, spawn_rows),
            });
        }
        Ok(App {
            agents,
            focused: 0,
            zoomed: false,
        })
    }

    pub fn focused_agent(&self) -> Option<&AgentRuntime> {
        self.agents.get(self.focused)
    }

    pub fn focus_next(&mut self) {
        if !self.agents.is_empty() {
            self.focused = (self.focused + 1) % self.agents.len();
        }
    }

    pub fn focus_prev(&mut self) {
        if !self.agents.is_empty() {
            self.focused = (self.focused + self.agents.len() - 1) % self.agents.len();
        }
    }

    /// Resize the focused agent's PTY to match its rendered pane, if it changed.
    pub fn sync_focused_size(&mut self, cols: u16, rows: u16) {
        if let Some(a) = self.agents.get_mut(self.focused) {
            if a.size != (cols, rows) {
                a.session.resize(cols, rows);
                a.size = (cols, rows);
            }
        }
    }

    pub fn send_to_focused(&self, bytes: Vec<u8>) {
        if let Some(a) = self.focused_agent() {
            a.session.send(bytes);
        }
    }
}
