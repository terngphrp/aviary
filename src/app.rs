//! Application state: fleets of agents, focus, multi-select, view mode.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::{config::Config, harness, pty::PtySession, worktree};

pub struct AgentRuntime {
    pub name: String,
    pub harness: String,
    pub description: Option<String>,
    pub fleet: usize,
    pub worktree: PathBuf,
    pub session: PtySession,
    /// Current PTY size; resized lazily when this agent is shown.
    pub size: (u16, u16),
}

impl AgentRuntime {
    pub fn state(&self) -> crate::state::AgentState {
        crate::state::AgentState::derive(
            self.session.is_done(),
            self.session.exit_ok(),
            self.session.idle_for(),
            crate::state::STALL,
        )
    }
}

pub struct Fleet {
    pub name: String,
    pub description: Option<String>,
    /// Indices into `App::agents`.
    pub members: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Sidebar,
    Grid,
}

pub struct App {
    pub agents: Vec<AgentRuntime>,
    pub fleets: Vec<Fleet>,
    /// Agent indices in display order (grouped by fleet).
    pub display: Vec<usize>,
    /// Currently focused agent index.
    pub focused: usize,
    /// Multi-selected agent indices (broadcast target + grid set).
    pub selected: HashSet<usize>,
    pub view: View,
    /// Active pane position within the current grid set.
    pub grid_focus: usize,
    /// In Grid view: false = NAV (switch panes), true = DRIVE (keys → agent).
    pub grid_drive: bool,
    /// `Some(buffer)` while composing a broadcast line.
    pub broadcast: Option<String>,
    /// `Some(buffer)` while naming a new fleet (group) from the selection.
    pub naming: Option<String>,
    /// `Some((agent_idx, text))` while showing a change log instead of the preview.
    pub changelog: Option<(usize, String)>,
}

impl App {
    pub fn launch(cfg: &Config, base: &Path, spawn_cols: u16, spawn_rows: u16) -> crate::Result<App> {
        let mut agents = Vec::new();
        let mut fleets = Vec::new();
        let mut display = Vec::new();

        for (fi, fc) in cfg.fleets.iter().enumerate() {
            let mut members = Vec::new();
            for a in &fc.agents {
                let dest = base.join(".aviary/worktrees").join(&a.name);
                let branch = format!("aviary/{}", a.name);
                let repo = Path::new(&a.repo);
                let wt = worktree::ensure(repo, &branch, &dest)
                    .map_err(|e| format!("agent '{}': {e}", a.name))?;

                let cmd = harness::build_command(a, &wt);
                let session = PtySession::spawn(cmd, spawn_cols, spawn_rows)
                    .map_err(|e| format!("agent '{}': {e}", a.name))?;

                let idx = agents.len();
                agents.push(AgentRuntime {
                    name: a.name.clone(),
                    harness: a.harness.clone(),
                    description: a.description.clone(),
                    fleet: fi,
                    worktree: wt,
                    session,
                    size: (spawn_cols, spawn_rows),
                });
                members.push(idx);
                display.push(idx);
            }
            fleets.push(Fleet {
                name: fc.name.clone(),
                description: fc.description.clone(),
                members,
            });
        }

        Ok(App {
            agents,
            fleets,
            display,
            focused: 0,
            selected: HashSet::new(),
            view: View::Sidebar,
            grid_focus: 0,
            grid_drive: false,
            broadcast: None,
            naming: None,
            changelog: None,
        })
    }

    pub fn input_active(&self) -> bool {
        self.broadcast.is_some() || self.naming.is_some()
    }

    /// Reap finished children so their state resolves to done/error.
    pub fn poll_states(&mut self) {
        for a in &mut self.agents {
            a.session.poll_exit();
        }
    }

    /// Agents that need attention (error/idle), most urgent first — the
    /// "Top-N that need you" triage list.
    pub fn needs_you(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self
            .display
            .iter()
            .copied()
            .filter(|&i| self.agents[i].state().needs_you())
            .collect();
        v.sort_by_key(|&i| self.agents[i].state().rank());
        v
    }

    /// Toggle the change-log panel for the focused agent.
    pub fn toggle_changelog(&mut self) {
        if matches!(self.changelog, Some((i, _)) if i == self.focused) {
            self.changelog = None;
        } else if let Some(a) = self.agents.get(self.focused) {
            let text = crate::changelog::summary(&a.worktree);
            self.changelog = Some((self.focused, text));
        }
    }

    fn display_pos(&self) -> usize {
        self.display.iter().position(|&i| i == self.focused).unwrap_or(0)
    }

    pub fn focus_next(&mut self) {
        if self.display.is_empty() {
            return;
        }
        let p = (self.display_pos() + 1) % self.display.len();
        self.focused = self.display[p];
    }

    pub fn focus_prev(&mut self) {
        if self.display.is_empty() {
            return;
        }
        let p = (self.display_pos() + self.display.len() - 1) % self.display.len();
        self.focused = self.display[p];
    }

    pub fn toggle_select(&mut self) {
        if !self.selected.insert(self.focused) {
            self.selected.remove(&self.focused);
        }
    }

    pub fn select_focused_fleet(&mut self) {
        if let Some(a) = self.agents.get(self.focused) {
            let members = self.fleets[a.fleet].members.clone();
            let all = members.iter().all(|i| self.selected.contains(i));
            for i in members {
                if all {
                    self.selected.remove(&i);
                } else {
                    self.selected.insert(i);
                }
            }
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
    }

    pub fn select_all(&mut self) {
        self.selected = self.display.iter().copied().collect();
    }

    /// Agents shown in the grid: the selection (in display order) if any, else
    /// just the focused agent.
    pub fn grid_set(&self) -> Vec<usize> {
        if self.selected.is_empty() {
            vec![self.focused]
        } else {
            self.display
                .iter()
                .copied()
                .filter(|i| self.selected.contains(i))
                .collect()
        }
    }

    pub fn enter_grid(&mut self) {
        self.view = View::Grid;
        self.grid_focus = 0;
        self.grid_drive = false; // start in NAV so any pane is reachable
    }

    pub fn grid_select(&mut self, pane: usize) {
        let n = self.grid_set().len();
        if pane < n {
            self.grid_focus = pane;
        }
    }

    /// Create a new fleet from the selected agents (the "+ group" action).
    /// Agents move out of their old fleets; empty fleets are dropped. Runtime
    /// only — not persisted to aviary.toml yet.
    pub fn group_selected(&mut self, name: String) {
        let name = name.trim().to_string();
        if self.selected.is_empty() || name.is_empty() {
            return;
        }
        let members: Vec<usize> = self
            .display
            .iter()
            .copied()
            .filter(|i| self.selected.contains(i))
            .collect();
        for f in &mut self.fleets {
            f.members.retain(|i| !self.selected.contains(i));
        }
        self.fleets.push(Fleet {
            name,
            description: None,
            members,
        });
        self.fleets.retain(|f| !f.members.is_empty());
        self.reindex();
        self.selected.clear();
    }

    fn reindex(&mut self) {
        for (fi, f) in self.fleets.iter().enumerate() {
            for &m in &f.members {
                self.agents[m].fleet = fi;
            }
        }
        self.display = self
            .fleets
            .iter()
            .flat_map(|f| f.members.iter().copied())
            .collect();
        if !self.display.contains(&self.focused) {
            if let Some(&first) = self.display.first() {
                self.focused = first;
            }
        }
    }

    /// The agent index of the active grid pane.
    pub fn grid_active_agent(&self) -> Option<usize> {
        let set = self.grid_set();
        set.get(self.grid_focus.min(set.len().saturating_sub(1))).copied()
    }

    /// Spatial pane navigation within the grid (arrows/hjkl).
    pub fn grid_move(&mut self, dir: crate::grid::Dir) {
        let n = self.grid_set().len();
        let cur = self.grid_focus.min(n.saturating_sub(1));
        self.grid_focus = crate::grid::neighbor(n, cur, dir);
    }

    pub fn grid_cycle(&mut self, forward: bool) {
        let n = self.grid_set().len();
        if n == 0 {
            return;
        }
        self.grid_focus = if forward {
            (self.grid_focus + 1) % n
        } else {
            (self.grid_focus + n - 1) % n
        };
    }

    pub fn resize_agent(&mut self, idx: usize, cols: u16, rows: u16) {
        if let Some(a) = self.agents.get_mut(idx) {
            if a.size != (cols, rows) {
                a.session.resize(cols, rows);
                a.size = (cols, rows);
            }
        }
    }

    pub fn send_to(&self, idx: usize, bytes: Vec<u8>) {
        if let Some(a) = self.agents.get(idx) {
            a.session.send(bytes);
        }
    }

    /// Send a line (+Enter) to every selected agent. Falls back to the focused
    /// agent if nothing is selected.
    pub fn broadcast_line(&self, line: &str) {
        let targets = self.grid_set();
        for idx in targets {
            if let Some(a) = self.agents.get(idx) {
                let mut bytes = line.as_bytes().to_vec();
                bytes.push(b'\r');
                a.session.send(bytes);
            }
        }
    }

    pub fn selected_count(&self) -> usize {
        self.selected.len()
    }
}
