//! Application state: fleets of agents, focus, multi-select, view mode.

use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
};

/// How many recent bus commands the in-memory log keeps for the UI panel.
const BUS_LOG_CAP: usize = 50;

use crate::{
    config::{AgentConfig, Config, FleetConfig},
    control::Command,
    harness,
    pty::PtySession,
    state::AgentState,
    worktree,
};

pub struct AgentRuntime {
    pub name: String,
    pub harness: String,
    pub description: Option<String>,
    /// Source repo the worktree was cut from — kept so the layout can be saved
    /// back to a re-launchable aviary.toml (the worktree path alone isn't enough).
    pub repo: String,
    /// Task/prompt this agent launched with, preserved for the same reason.
    pub task: Option<String>,
    pub fleet: usize,
    pub worktree: PathBuf,
    pub session: PtySession,
    /// Current PTY size; resized lazily when this agent is shown.
    pub size: (u16, u16),
    /// Self-reported state (via `aviary ctl state`); overrides the heuristic.
    pub manual_state: Option<AgentState>,
    /// Killed agents stay in the Vec (to keep indices stable) but leave the UI.
    pub dead: bool,
}

impl AgentRuntime {
    pub fn state(&self) -> AgentState {
        if self.dead {
            return AgentState::Finished;
        }
        let idle = self.session.idle_for();
        // A real process exit outranks any (possibly stale) self-reported state.
        if self.session.is_done() {
            return AgentState::derive(true, self.session.exit_ok(), idle, crate::state::STALL);
        }
        match self.manual_state {
            // Hook-reported state wins — but a "running" claim that's gone silent
            // past the stall threshold is treated as idle (a hook we never got),
            // so a hang mid-tool still surfaces in triage.
            Some(AgentState::Running) if idle >= crate::state::STALL => AgentState::Idle,
            Some(s) => s,
            None => AgentState::derive(false, None, idle, crate::state::STALL),
        }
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
    /// Transient one-line status (e.g. "saved layout"), cleared on the next key.
    pub status: Option<String>,
    /// In-memory tail of recently applied bus commands, for the UI panel — so the
    /// renderer never touches the filesystem on the hot path.
    pub bus: VecDeque<Command>,
    /// Project root (where .aviary/ lives) — for live spawns.
    base: PathBuf,
    /// Repo used for live `ctl spawn` when none is given.
    default_repo: String,
    /// PTY size new live agents start at (resized when shown).
    spawn_size: (u16, u16),
    /// Config file the layout came from; where `save_layout` writes back. `None`
    /// for in-memory fleets (`aviary plan`) → save falls back to `base/aviary.toml`.
    config_path: Option<PathBuf>,
}

impl App {
    pub fn launch(
        cfg: &Config,
        base: &Path,
        spawn_cols: u16,
        spawn_rows: u16,
        config_path: Option<PathBuf>,
    ) -> crate::Result<App> {
        let default_repo = cfg
            .fleets
            .iter()
            .flat_map(|f| f.agents.first())
            .next()
            .map(|a| a.repo.clone())
            .unwrap_or_else(|| base.display().to_string());

        let mut app = App {
            agents: Vec::new(),
            fleets: Vec::new(),
            display: Vec::new(),
            focused: 0,
            selected: HashSet::new(),
            view: View::Sidebar,
            grid_focus: 0,
            grid_drive: false,
            broadcast: None,
            naming: None,
            changelog: None,
            status: None,
            bus: VecDeque::new(),
            config_path,
            base: base.to_path_buf(),
            default_repo,
            spawn_size: (spawn_cols, spawn_rows),
        };

        for fc in &cfg.fleets {
            let fi = app.fleets.len();
            app.fleets.push(Fleet {
                name: fc.name.clone(),
                description: fc.description.clone(),
                members: Vec::new(),
            });
            for a in &fc.agents {
                app.spawn_into_fleet(a, fi)?;
            }
        }
        Ok(app)
    }

    /// Spawn one agent (worktree + PTY) and attach it to fleet `fi`.
    fn spawn_into_fleet(&mut self, a: &AgentConfig, fi: usize) -> crate::Result<usize> {
        let dest = self.base.join(".aviary/worktrees").join(&a.name);
        let branch = format!("aviary/{}", a.name);
        let wt = worktree::ensure(Path::new(&a.repo), &branch, &dest)
            .map_err(|e| format!("agent '{}': {e}", a.name))?;
        let cmd = harness::build_command(a, &wt);
        let (c, r) = self.spawn_size;
        let session =
            PtySession::spawn(cmd, c, r).map_err(|e| format!("agent '{}': {e}", a.name))?;

        // Record the spawned pid so `aviary clean` can reap this exact process
        // later (precise tree-kill), instead of guessing orphans from cwd.
        if let Some(pid) = session.pid() {
            crate::registry::record(
                &self.base,
                &crate::registry::Entry {
                    pid,
                    name: a.name.clone(),
                    worktree: wt.clone(),
                },
            );
        }

        let idx = self.agents.len();
        self.agents.push(AgentRuntime {
            name: a.name.clone(),
            harness: a.harness.clone(),
            description: a.description.clone(),
            repo: a.repo.clone(),
            task: a.task.clone(),
            fleet: fi,
            worktree: wt,
            session,
            size: self.spawn_size,
            manual_state: None,
            dead: false,
        });
        self.fleets[fi].members.push(idx);
        self.display.push(idx);
        Ok(idx)
    }

    fn find_agent(&self, name: &str) -> Option<usize> {
        self.agents
            .iter()
            .position(|a| !a.dead && a.name == name)
    }

    /// Apply one control-channel command live.
    pub fn apply(&mut self, cmd: Command) {
        // Record every applied command for the bus-log panel (newest last).
        self.bus.push_back(cmd.clone());
        if self.bus.len() > BUS_LOG_CAP {
            self.bus.pop_front();
        }
        match cmd {
            Command::Spawn {
                name,
                harness,
                task,
                description,
                fleet,
                repo,
            } => {
                if self.find_agent(&name).is_some() {
                    return; // name in use — ignore
                }
                let fleet_name = fleet.unwrap_or_else(|| "spawned".to_string());
                let fi = self
                    .fleets
                    .iter()
                    .position(|f| f.name == fleet_name)
                    .unwrap_or_else(|| {
                        self.fleets.push(Fleet {
                            name: fleet_name.clone(),
                            description: None,
                            members: Vec::new(),
                        });
                        self.fleets.len() - 1
                    });
                let cfg = AgentConfig {
                    name,
                    harness: harness.unwrap_or_else(|| "claude".to_string()),
                    description,
                    task,
                    repo: repo.unwrap_or_else(|| self.default_repo.clone()),
                };
                let _ = self.spawn_into_fleet(&cfg, fi);
            }
            Command::Send { to, text } => {
                if let Some(i) = self.find_agent(&to) {
                    let mut b = text.into_bytes();
                    b.push(b'\r');
                    self.agents[i].session.send(b);
                }
            }
            Command::Broadcast { to, all, text } => {
                let targets: Vec<usize> = if all {
                    self.display.clone()
                } else {
                    to.iter().filter_map(|n| self.find_agent(n)).collect()
                };
                for i in targets {
                    let mut b = text.clone().into_bytes();
                    b.push(b'\r');
                    self.agents[i].session.send(b);
                }
            }
            Command::Note { name, description } => {
                if let Some(i) = self.find_agent(&name) {
                    self.agents[i].description = Some(description);
                }
            }
            Command::State { name, state } => {
                if let Some(i) = self.find_agent(&name) {
                    self.agents[i].manual_state = AgentState::from_label(&state);
                }
            }
            Command::Kill { name } => {
                if let Some(i) = self.find_agent(&name) {
                    // Non-blocking: don't freeze the TUI on the grace period.
                    self.agents[i].session.kill_nonblocking();
                    self.agents[i].dead = true;
                    for f in &mut self.fleets {
                        f.members.retain(|&m| m != i);
                    }
                    self.selected.remove(&i);
                    self.reindex();
                }
            }
        }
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
    /// Agents move out of their old fleets; empty fleets are dropped. The new
    /// grouping lives in memory until you explicitly save it (`w` → `save_layout`).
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

    /// Snapshot the current runtime fleets/grouping as a re-launchable `Config`.
    /// Dead agents and empty fleets are dropped (no point persisting them).
    pub fn to_config(&self) -> Config {
        let fleets = self
            .fleets
            .iter()
            .map(|f| FleetConfig {
                name: f.name.clone(),
                description: f.description.clone(),
                agents: f
                    .members
                    .iter()
                    .map(|&i| &self.agents[i])
                    .filter(|a| !a.dead)
                    .map(|a| AgentConfig {
                        name: a.name.clone(),
                        harness: a.harness.clone(),
                        description: a.description.clone(),
                        task: a.task.clone(),
                        repo: a.repo.clone(),
                    })
                    .collect::<Vec<_>>(),
            })
            .filter(|f| !f.agents.is_empty())
            .collect();
        Config { fleets }
    }

    /// Write the current layout to `<base>/aviary.toml` (the `w` action). Sets a
    /// transient status either way so the operator gets feedback. Explicit, never
    /// automatic, so it can't clobber a hand-written config behind your back.
    pub fn save_layout(&mut self) {
        let path = self
            .config_path
            .clone()
            .unwrap_or_else(|| self.base.join("aviary.toml"));
        self.status = Some(match self.to_config().save(&path) {
            Ok(()) => format!("saved layout → {}", path.display()),
            Err(e) => format!("save failed: {e}"),
        });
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
