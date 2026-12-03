//! Application state: fleets of agents, focus, multi-select, view mode.

use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender},
};

/// How many recent bus commands the in-memory log keeps for the UI panel.
const BUS_LOG_CAP: usize = 50;

use crate::{
    card::{self, Card},
    check::{self, CheckStatus},
    config::{AgentConfig, Config, FleetConfig},
    control::Command,
    harness::{self, Launch},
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
    /// Put to sleep: process stopped on purpose, row kept, wakeable.
    pub asleep: bool,
    /// Conversation id reported by the agent's SessionStart hook.
    pub session_id: Option<String>,
    /// The command checked after each turn (its own, else the config default).
    pub check_command: Option<String>,
    /// The agent's own `check` from config, kept apart from the inherited
    /// default so saving the layout doesn't copy the default onto every agent.
    own_check: Option<String>,
    pub check: CheckStatus,
    /// Bumped whenever the work changes or a check is replaced; a result
    /// carrying an older number is for work that no longer exists.
    check_generation: u64,
    check_run: Option<check::Running>,
    /// State seen on the previous frame, to spot the moment a turn ends.
    last_state: AgentState,
    /// Running cost per conversation, as reported by claude. Kept per
    /// conversation because the figure restarts from zero with each one.
    costs: BTreeMap<String, f64>,
}

impl AgentRuntime {
    pub fn state(&self) -> AgentState {
        if self.dead {
            return AgentState::Finished;
        }
        if self.asleep {
            return AgentState::Sleeping;
        }
        let idle = self.session.idle_for();
        // A real process exit outranks any (possibly stale) self-reported state.
        if self.session.is_done() {
            return AgentState::derive(true, self.session.exit_ok(), idle, crate::state::STALL);
        }
        match self.manual_state {
            // Hook-reported state wins — but a "running" claim that's gone silent
            // past the stall threshold is downgraded to quiet (a hook we never
            // got), so a hang mid-tool still surfaces in triage.
            Some(AgentState::Running) if idle >= crate::state::STALL => AgentState::Quiet,
            Some(s) => s,
            None => AgentState::derive(false, None, idle, crate::state::STALL),
        }
    }

    /// Total reported cost across this agent's conversations; `None` when
    /// nothing has been reported (which is not the same as zero).
    pub fn cost_usd(&self) -> Option<f64> {
        (!self.costs.is_empty()).then(|| self.costs.values().sum())
    }

    /// Something here stays wrong until the operator acts.
    pub fn is_alarm(&self) -> bool {
        self.state().is_alarm() || self.check.is_alarm()
    }
}

pub struct Fleet {
    pub name: String,
    pub description: Option<String>,
    /// Indices into `App::agents`.
    pub members: Vec<usize>,
}

/// What happened to one line that arrived on the control bus.
#[derive(Debug, Clone)]
pub enum BusEvent {
    Applied(Command),
    /// The command was understood but couldn't be carried out (and why).
    Failed(Command, String),
    /// The line wasn't a command at all.
    Invalid(String),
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
    /// A failure the operator hasn't acknowledged yet. Unlike `status` it
    /// stays up, in every view, until dismissed with Esc.
    pub alert: Option<String>,
    /// In-memory tail of recent bus traffic, for the UI panel — so the renderer
    /// never touches the filesystem on the hot path.
    pub bus: VecDeque<BusEvent>,
    /// Project root (where .aviary/ lives) — for live spawns.
    base: PathBuf,
    /// Repo used for live `ctl spawn` when none is given.
    default_repo: String,
    /// PTY size new live agents start at (resized when shown).
    spawn_size: (u16, u16),
    /// Config file the layout came from; where `save_layout` writes back. `None`
    /// for in-memory fleets (`aviary plan`) → save falls back to `base/aviary.toml`.
    config_path: Option<PathBuf>,
    /// Check command from the operator's config for agents without their own.
    default_check: Option<String>,
    check_done: (Sender<check::Finished>, Receiver<check::Finished>),
    /// Agents waiting for a free check slot, oldest first.
    check_queue: VecDeque<usize>,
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
            alert: None,
            bus: VecDeque::new(),
            config_path,
            default_check: cfg.check.clone(),
            check_done: check::channel(),
            check_queue: VecDeque::new(),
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
        // The name becomes a directory, a branch and a file name.
        if !card::valid_name(&a.name) {
            return Err(format!(
                "agent name '{}' must be 1-40 letters, digits, '-' or '_' (not starting with '-')",
                a.name
            )
            .into());
        }
        let dest = self.base.join(".aviary/worktrees").join(&a.name);
        // A worktree that already exists carries earlier work. If the agent
        // left a conversation behind, continue it rather than replay the task.
        let previous = dest
            .exists()
            .then(|| card::load(&self.base, &a.name))
            .flatten()
            .and_then(|c| c.session_id);
        let launch = match &previous {
            Some(session) => Launch::Resume(Some(session)),
            None => Launch::Fresh,
        };

        let branch = format!("aviary/{}", a.name);
        let wt = worktree::ensure(Path::new(&a.repo), &branch, &dest)
            .map_err(|e| format!("agent '{}': {e}", a.name))?;
        let cmd = harness::build_command(a, &wt, launch);
        let (c, r) = self.spawn_size;
        let session =
            PtySession::spawn(cmd, c, r).map_err(|e| format!("agent '{}': {e}", a.name))?;
        self.register_pid(&a.name, &wt, &session);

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
            asleep: false,
            session_id: previous,
            check_command: a.check.clone().or_else(|| self.default_check.clone()),
            own_check: a.check.clone(),
            check: CheckStatus::NotRun,
            check_generation: 0,
            check_run: None,
            last_state: AgentState::Running,
            costs: BTreeMap::new(),
        });
        self.fleets[fi].members.push(idx);
        self.display.push(idx);
        Ok(idx)
    }

    /// Record the spawned pid so `aviary clean` can reap this exact process
    /// later (precise tree-kill), instead of guessing orphans from cwd.
    fn register_pid(&self, name: &str, worktree: &Path, session: &PtySession) {
        if let Some(pid) = session.pid() {
            crate::registry::record(
                &self.base,
                &crate::registry::Entry {
                    pid,
                    name: name.to_string(),
                    worktree: worktree.to_path_buf(),
                },
            );
        }
    }

    fn find_agent(&self, name: &str) -> Option<usize> {
        self.agents
            .iter()
            .position(|a| !a.dead && a.name == name)
    }

    /// Apply one control-channel command live and log how it went. A command
    /// that couldn't be carried out is kept in the log as failed and raised as a
    /// status toast — the sender gets no reply, so the cockpit is where it shows.
    pub fn apply(&mut self, cmd: Command) {
        let event = match self.execute(cmd.clone()) {
            Ok(()) => BusEvent::Applied(cmd),
            Err(why) => {
                self.alert = Some(format!("bus: {why}"));
                BusEvent::Failed(cmd, why)
            }
        };
        // Cost ticks arrive constantly; they'd push everything else out of the log.
        if !matches!(event, BusEvent::Applied(Command::Cost { .. })) {
            self.log_bus(event);
        }
    }

    /// Record a bus line that didn't parse as a command.
    pub fn report_invalid(&mut self, line: String) {
        self.alert = Some("bus: ignored a line that isn't a valid command".to_string());
        self.log_bus(BusEvent::Invalid(line));
    }

    fn log_bus(&mut self, event: BusEvent) {
        self.bus.push_back(event);
        if self.bus.len() > BUS_LOG_CAP {
            self.bus.pop_front();
        }
    }

    fn require_agent(&self, name: &str) -> Result<usize, String> {
        self.find_agent(name)
            .ok_or_else(|| format!("no agent named '{name}'"))
    }

    fn send_line(&self, idx: usize, text: &str) {
        let mut bytes = text.as_bytes().to_vec();
        bytes.push(b'\r');
        self.agents[idx].session.send(bytes);
    }

    fn execute(&mut self, cmd: Command) -> Result<(), String> {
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
                    return Err(format!("spawn: name '{name}' is already in use"));
                }
                // The bus is writable by the agents themselves, so a spawn may
                // only ask for things the operator already set up: a harness we
                // know, in a repo this cockpit is already working in.
                let harness = harness.unwrap_or_else(|| "claude".to_string());
                if !harness::KNOWN_HARNESSES.contains(&harness.as_str()) {
                    return Err(format!("spawn: unknown harness '{harness}'"));
                }
                let repo = repo.unwrap_or_else(|| self.default_repo.clone());
                if !self.is_known_repo(&repo) {
                    return Err(format!("spawn: repo '{repo}' is not one this cockpit was started with"));
                }
                let fleet_name = fleet.unwrap_or_else(|| "spawned".to_string());
                let existing = self.fleets.iter().position(|f| f.name == fleet_name);
                let fi = existing.unwrap_or_else(|| {
                    self.fleets.push(Fleet {
                        name: fleet_name.clone(),
                        description: None,
                        members: Vec::new(),
                    });
                    self.fleets.len() - 1
                });
                let cfg = AgentConfig {
                    name,
                    harness,
                    description,
                    task,
                    repo,
                    // Never taken from the bus: the config default applies.
                    check: None,
                };
                if let Err(e) = self.spawn_into_fleet(&cfg, fi) {
                    // Don't leave behind the fleet we only created for this agent.
                    if existing.is_none() {
                        self.fleets.pop();
                    }
                    return Err(format!("spawn failed: {e}"));
                }
                Ok(())
            }
            Command::Send { to, text } => {
                let i = self.require_agent(&to)?;
                self.send_line(i, &text);
                Ok(())
            }
            Command::Broadcast { to, all, text } => {
                let (targets, missing): (Vec<usize>, Vec<String>) = if all {
                    (self.display.clone(), Vec::new())
                } else {
                    let found = to.iter().filter_map(|n| self.find_agent(n)).collect();
                    let missing = to
                        .iter()
                        .filter(|n| self.find_agent(n).is_none())
                        .cloned()
                        .collect();
                    (found, missing)
                };
                // Reachable agents still get the line; the rest are reported.
                for i in targets {
                    self.send_line(i, &text);
                }
                if missing.is_empty() {
                    Ok(())
                } else {
                    Err(format!("broadcast: no agent named {}", missing.join(", ")))
                }
            }
            Command::Note { name, description } => {
                let i = self.require_agent(&name)?;
                self.agents[i].description = Some(description);
                Ok(())
            }
            Command::State { name, state } => {
                let i = self.require_agent(&name)?;
                let parsed = AgentState::from_label(&state)
                    .ok_or_else(|| format!("state: unknown state '{state}' for '{name}'"))?;
                self.agents[i].manual_state = Some(parsed);
                Ok(())
            }
            Command::Kill { name } => {
                let i = self.require_agent(&name)?;
                // Non-blocking: don't freeze the TUI on the grace period.
                self.agents[i].session.kill_nonblocking();
                self.agents[i].dead = true;
                self.drop_check(i);
                card::remove(&self.base, &name);
                for f in &mut self.fleets {
                    f.members.retain(|&m| m != i);
                }
                self.selected.remove(&i);
                self.reindex();
                Ok(())
            }
            Command::Session { name, session_id } => {
                let i = self.require_agent(&name)?;
                if !card::valid_session_id(&session_id) {
                    return Err(format!("session: '{name}' reported an id that doesn't look like one"));
                }
                self.agents[i].session_id = Some(session_id);
                self.checkpoint(i).map_err(|e| format!("session: could not save wake card for '{name}': {e}"))
            }
            Command::Cost { name, session_id, usd } => {
                let i = self.require_agent(&name)?;
                if !usd.is_finite() || usd < 0.0 {
                    return Err(format!("cost: '{name}' reported a figure that isn't a cost"));
                }
                // The figure only grows within a conversation; keep the high-water mark.
                let seen = self.agents[i].costs.entry(session_id).or_insert(0.0);
                *seen = seen.max(usd);
                Ok(())
            }
        }
    }

    /// Is `repo` one an agent here already runs in (or the default)? Compared
    /// as real paths so `./x` and `/abs/x` count as the same place.
    fn is_known_repo(&self, repo: &str) -> bool {
        let real = |p: &str| Path::new(p).canonicalize().ok();
        let Some(wanted) = real(repo) else {
            return false;
        };
        std::iter::once(self.default_repo.as_str())
            .chain(self.agents.iter().map(|a| a.repo.as_str()))
            .any(|known| real(known).as_ref() == Some(&wanted))
    }

    /// Write this agent's wake card with what we currently know.
    fn checkpoint(&self, idx: usize) -> crate::Result<()> {
        let a = &self.agents[idx];
        card::save(
            &self.base,
            &Card {
                name: a.name.clone(),
                session_id: a.session_id.clone(),
                asleep: a.asleep,
            },
        )
    }

    /// Sleep or wake the focused agent (the `z` key).
    pub fn toggle_sleep(&mut self) {
        let idx = self.focused;
        let Some(a) = self.agents.get(idx).filter(|a| !a.dead) else {
            return;
        };
        let (name, asleep) = (a.name.clone(), a.asleep);
        let result = if asleep { self.wake(idx) } else { self.sleep(idx) };
        match result {
            Ok(msg) => self.status = Some(msg),
            Err(why) => self.alert = Some(format!("{name}: {why}")),
        }
    }

    /// Stop the agent's process but keep its row, worktree and conversation.
    fn sleep(&mut self, idx: usize) -> Result<String, String> {
        let state = self.agents[idx].state();
        if matches!(state, AgentState::Finished | AgentState::Error) {
            return Err("already exited — nothing to put to sleep".to_string());
        }
        // Stopping mid-turn can cut a file write in half.
        if state == AgentState::Running {
            return Err("still working — sleep it once the turn ends".to_string());
        }
        // Card first: if we can't record how to wake it, don't stop it.
        self.agents[idx].asleep = true;
        if let Err(e) = self.checkpoint(idx) {
            self.agents[idx].asleep = false;
            return Err(format!("could not write wake card, left running: {e}"));
        }
        self.agents[idx].session.kill_nonblocking();
        self.drop_check(idx);
        Ok(format!("{} is asleep — z to wake", self.agents[idx].name))
    }

    /// Start the agent again in its existing worktree, in the same conversation.
    fn wake(&mut self, idx: usize) -> Result<String, String> {
        let a = &self.agents[idx];
        // Deliberately not `worktree::ensure`: recreating a missing worktree
        // would reset the branch and bury the agent's commits.
        if !a.worktree.is_dir() {
            return Err(format!("worktree {} is gone — cannot wake", a.worktree.display()));
        }
        let cfg = AgentConfig {
            name: a.name.clone(),
            harness: a.harness.clone(),
            description: a.description.clone(),
            task: a.task.clone(),
            repo: a.repo.clone(),
            check: a.own_check.clone(),
        };
        let cmd = harness::build_command(&cfg, &a.worktree, Launch::Resume(a.session_id.as_deref()));
        let (cols, rows) = a.size;
        let session = PtySession::spawn(cmd, cols, rows).map_err(|e| format!("wake failed: {e}"))?;
        self.register_pid(&a.name, &a.worktree, &session);

        let a = &mut self.agents[idx];
        a.session = session;
        a.asleep = false;
        a.manual_state = None;
        a.last_state = AgentState::Running;
        let name = a.name.clone();
        // The process is up; a stale "asleep" card would only matter to `clean`.
        self.checkpoint(idx).map_err(|e| format!("woke, but could not update wake card: {e}"))?;
        Ok(format!("{name} is awake"))
    }

    /// Run the focused agent's check now (the `v` key) — the only way to check
    /// agents that can't tell us when a turn ends.
    pub fn check_focused(&mut self) {
        let Some(a) = self.agents.get(self.focused).filter(|a| !a.dead) else {
            return;
        };
        if a.check_command.is_none() {
            self.status = Some("no check command — set `check = \"...\"` in aviary.toml".to_string());
            return;
        }
        self.queue_check(self.focused);
    }

    fn queue_check(&mut self, idx: usize) {
        let a = &mut self.agents[idx];
        a.check_generation += 1;
        a.check_run = None; // dropping the handle kills a check already running
        a.check = CheckStatus::Queued;
        if !self.check_queue.contains(&idx) {
            self.check_queue.push_back(idx);
        }
    }

    /// Forget any check for this agent: its work is changing or it's gone.
    fn drop_check(&mut self, idx: usize) {
        let a = &mut self.agents[idx];
        a.check_generation += 1;
        a.check_run = None;
        a.check = CheckStatus::NotRun;
        self.check_queue.retain(|&i| i != idx);
    }

    /// React to an agent changing state since the last frame.
    fn on_transition(&mut self, idx: usize, now: AgentState) {
        match now {
            // The turn (or the process) just ended: that's the moment to check.
            AgentState::Idle | AgentState::Finished => {
                if self.agents[idx].check_command.is_some() && !self.agents[idx].dead {
                    self.queue_check(idx);
                }
            }
            // Working again: whatever we knew about the old work is stale.
            AgentState::Running => self.drop_check(idx),
            _ => {}
        }
    }

    fn collect_finished_checks(&mut self) {
        while let Ok(done) = self.check_done.1.try_recv() {
            let Some(a) = self.agents.get_mut(done.agent) else {
                continue;
            };
            if a.check_generation != done.generation {
                continue; // the work moved on while this ran
            }
            a.check_run = None;
            if done.status.is_alarm() {
                let what = match &done.status {
                    CheckStatus::Unrunnable(_) => "check could not run",
                    _ => "check failed",
                };
                self.alert = Some(format!("{}: {what} — c for details", a.name));
            }
            a.check = done.status;
        }
    }

    fn start_queued_checks(&mut self) {
        let mut running = self.agents.iter().filter(|a| a.check_run.is_some()).count();
        while running < check::MAX_CONCURRENT {
            let Some(idx) = self.check_queue.pop_front() else {
                break;
            };
            let a = &mut self.agents[idx];
            let Some(command) = a.check_command.clone() else {
                continue;
            };
            a.check = CheckStatus::Running;
            a.check_run = Some(check::start(
                idx,
                a.check_generation,
                &command,
                &a.worktree,
                check::TIMEOUT,
                self.check_done.0.clone(),
            ));
            running += 1;
        }
    }

    /// Scroll the pane in view back (positive) or forward through its history.
    pub fn scroll_view(&mut self, rows: isize) {
        let idx = match self.view {
            View::Sidebar => Some(self.focused),
            View::Grid => self.grid_active_agent(),
        };
        if let Some(a) = idx.and_then(|i| self.agents.get(i)) {
            a.session.scroll_by(rows);
        }
    }

    pub fn input_active(&self) -> bool {
        self.broadcast.is_some() || self.naming.is_some()
    }

    /// Per-frame bookkeeping: reap exited children, notice turns ending, and
    /// keep the check queue moving.
    pub fn poll_states(&mut self) {
        for a in &mut self.agents {
            a.session.poll_exit();
        }
        self.collect_finished_checks();
        for idx in 0..self.agents.len() {
            let now = self.agents[idx].state();
            if now != self.agents[idx].last_state {
                self.agents[idx].last_state = now;
                self.on_transition(idx, now);
            }
        }
        self.start_queued_checks();
    }

    /// Agents with something broken that waits on you (error, blocked, a
    /// failed or unrunnable check), most urgent first.
    pub fn needs_you(&self) -> Vec<usize> {
        self.shown_where(|a| a.is_alarm())
    }

    /// Agents free for their next instruction and otherwise fine.
    pub fn ready(&self) -> Vec<usize> {
        self.shown_where(|a| a.state().is_ready() && !a.is_alarm())
    }

    fn shown_where(&self, keep: impl Fn(&AgentRuntime) -> bool) -> Vec<usize> {
        let mut v: Vec<usize> = self
            .display
            .iter()
            .copied()
            .filter(|&i| keep(&self.agents[i]))
            .collect();
        v.sort_by_key(|&i| self.agents[i].state().rank());
        v
    }

    /// Reported cost across every agent, if any agent has reported one.
    pub fn total_cost_usd(&self) -> Option<f64> {
        let known: Vec<f64> = self.agents.iter().filter_map(AgentRuntime::cost_usd).collect();
        (!known.is_empty()).then(|| known.iter().sum())
    }

    /// Toggle the change-log panel for the focused agent.
    pub fn toggle_changelog(&mut self) {
        if matches!(self.changelog, Some((i, _)) if i == self.focused) {
            self.changelog = None;
        } else if let Some(a) = self.agents.get(self.focused) {
            let changes = crate::changelog::summary(&a.worktree);
            let text = match check_report(a) {
                Some(report) => format!("{report}\n\n{changes}"),
                None => changes,
            };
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
            // With no agents on screen (none launched, or the last one killed)
            // `focused` points at nothing; showing it would index out of range.
            if self.display.contains(&self.focused) {
                vec![self.focused]
            } else {
                Vec::new()
            }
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
                        check: a.own_check.clone(),
                    })
                    .collect::<Vec<_>>(),
            })
            .filter(|f| !f.agents.is_empty())
            .collect();
        Config {
            fleets,
            check: self.default_check.clone(),
        }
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
            // Typing into a pane you've scrolled back means typing blind.
            a.session.scroll_to_live();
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

/// What the check says about this agent, for the change-log panel: the command
/// that was run (so "passed" can be judged for what it is) and any output.
fn check_report(a: &AgentRuntime) -> Option<String> {
    let command = a.check_command.as_deref()?;
    let verdict = match &a.check {
        CheckStatus::NotRun => "not run for the current work".to_string(),
        CheckStatus::Queued => "queued".to_string(),
        CheckStatus::Running => "running…".to_string(),
        CheckStatus::Passed => "exited 0".to_string(),
        CheckStatus::Failed(_) => "FAILED".to_string(),
        CheckStatus::Unrunnable(_) => "COULD NOT RUN".to_string(),
    };
    let mut report = format!("check `{command}`: {verdict}");
    if let Some(detail) = a.check.detail().filter(|d| !d.trim().is_empty()) {
        report.push('\n');
        report.push_str(detail);
    }
    Some(report)
}

/// Shared fixtures: a throwaway git repo with a cockpit on top of it.
#[cfg(test)]
pub(crate) mod testkit {
    use super::*;
    use std::time::{Duration, Instant};

    pub fn git(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .output()
            .unwrap()
            .status
            .success();
        assert!(ok, "git {args:?} failed");
    }

    /// An empty project directory that is a git repo on `main` with one commit.
    pub fn project(tag: &str) -> PathBuf {
        let base = std::env::temp_dir().join(format!("aviary-app-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        git(&base, &["init", "-q", "-b", "main"]);
        std::fs::write(base.join("README"), "x\n").unwrap();
        git(&base, &["add", "."]);
        git(&base, &["commit", "-q", "-m", "init"]);
        base
    }

    pub fn shell_agent(name: &str, base: &Path, check: Option<&str>) -> AgentConfig {
        AgentConfig {
            name: name.to_string(),
            harness: "shell".to_string(),
            description: None,
            task: None,
            repo: base.display().to_string(),
            check: check.map(str::to_string),
        }
    }

    /// A cockpit over `base` running the given agents in one fleet.
    pub fn cockpit(base: &Path, agents: Vec<AgentConfig>) -> App {
        let fleets = if agents.is_empty() {
            vec![]
        } else {
            vec![FleetConfig { name: "fleet".into(), description: None, agents }]
        };
        App::launch(&Config { fleets, check: None }, base, 80, 24, None).unwrap()
    }

    pub fn report(app: &mut App, name: &str, state: &str) {
        app.apply(Command::State { name: name.into(), state: state.into() });
        app.poll_states();
    }

    /// Keep the cockpit ticking until `done` holds (or fail after 20s).
    pub fn tick_until(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let started = Instant::now();
        while !done(app) {
            assert!(started.elapsed() < Duration::from_secs(20), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
            app.poll_states();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::*;
    use super::*;

    fn empty_app(tag: &str) -> (App, PathBuf) {
        let base = project(tag);
        (cockpit(&base, vec![]), base)
    }

    fn spawn(name: &str, harness: &str, repo: &Path) -> Command {
        Command::Spawn {
            name: name.into(),
            harness: Some(harness.into()),
            task: None,
            description: None,
            fleet: None,
            repo: Some(repo.display().to_string()),
        }
    }

    fn failed_because(app: &App, needle: &str) -> bool {
        matches!(app.bus.back(), Some(BusEvent::Failed(_, why)) if why.contains(needle))
    }

    #[test]
    fn the_bus_cannot_spawn_outside_what_the_operator_set_up() {
        let (mut app, base) = empty_app("boundary");
        let elsewhere = project("boundary-other");

        app.apply(spawn("../..", "shell", &base));
        assert!(failed_because(&app, "agent name"), "a traversing name must be refused");

        app.apply(spawn("ok", "/bin/any-program", &base));
        assert!(failed_because(&app, "unknown harness"));

        app.apply(spawn("ok", "shell", &elsewhere));
        assert!(failed_because(&app, "not one this cockpit was started with"));

        assert!(app.agents.is_empty() && app.fleets.is_empty());
        for dir in [base, elsewhere] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn ending_a_turn_runs_the_check_and_a_failure_raises_an_alarm() {
        let base = project("check-fail");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, Some("echo boom; exit 1"))]);
        assert_eq!(app.agents[0].check, CheckStatus::NotRun);

        report(&mut app, "a", "idle");
        tick_until(&mut app, "check to finish", |app| !app.agents[0].check.is_pending());

        assert!(matches!(&app.agents[0].check, CheckStatus::Failed(out) if out.contains("boom")));
        assert_eq!(app.needs_you(), vec![0], "a failed check belongs in the red tier");
        assert!(app.ready().is_empty());
        assert!(app.alert.as_deref().is_some_and(|a| a.contains("check failed")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_passing_check_leaves_the_agent_merely_ready() {
        let base = project("check-pass");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, Some("true"))]);

        report(&mut app, "a", "idle");
        tick_until(&mut app, "check to finish", |app| !app.agents[0].check.is_pending());

        assert_eq!(app.agents[0].check, CheckStatus::Passed);
        assert!(app.needs_you().is_empty());
        assert_eq!(app.ready(), vec![0]);
        assert!(app.alert.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn going_back_to_work_discards_the_old_result() {
        let base = project("check-stale");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, Some("exit 1"))]);
        report(&mut app, "a", "idle");
        tick_until(&mut app, "check to finish", |app| !app.agents[0].check.is_pending());

        report(&mut app, "a", "running");

        assert_eq!(app.agents[0].check, CheckStatus::NotRun, "the result was for work that is changing");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_result_that_arrives_after_work_resumed_is_dropped() {
        let base = project("check-late");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, Some("sleep 1; exit 1"))]);
        report(&mut app, "a", "idle");
        tick_until(&mut app, "check to start", |app| app.agents[0].check == CheckStatus::Running);

        report(&mut app, "a", "running");
        std::thread::sleep(std::time::Duration::from_millis(1500));
        app.poll_states();

        assert_eq!(app.agents[0].check, CheckStatus::NotRun);
        assert!(app.alert.is_none(), "a cancelled check must not raise an alarm");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn only_so_many_checks_run_at_once() {
        let base = project("check-cap");
        let agents = ["a", "b", "c"].iter().map(|n| shell_agent(n, &base, Some("sleep 2"))).collect();
        let mut app = cockpit(&base, agents);

        for name in ["a", "b", "c"] {
            report(&mut app, name, "idle");
        }

        let running = app.agents.iter().filter(|a| a.check == CheckStatus::Running).count();
        let queued = app.agents.iter().filter(|a| a.check == CheckStatus::Queued).count();
        assert_eq!((running, queued), (check::MAX_CONCURRENT, 1));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_agent_without_a_check_command_is_never_checked() {
        let base = project("check-none");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);

        report(&mut app, "a", "idle");
        app.check_focused();

        assert_eq!(app.agents[0].check, CheckStatus::NotRun);
        assert!(app.status.as_deref().is_some_and(|s| s.contains("no check command")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_bus_spawned_agent_inherits_the_operators_check_and_cannot_bring_its_own() {
        let base = project("check-inherit");
        let cfg = Config {
            fleets: vec![FleetConfig {
                name: "fleet".into(),
                description: None,
                agents: vec![shell_agent("a", &base, None)],
            }],
            check: Some("true".into()),
        };
        let mut app = App::launch(&cfg, &base, 80, 24, None).unwrap();

        app.apply(spawn("b", "shell", &base));

        let b = app.agents.iter().find(|a| a.name == "b").expect("b spawned");
        assert_eq!(b.check_command.as_deref(), Some("true"));
        // saving must not copy the inherited default onto each agent
        let saved = app.to_config();
        assert_eq!(saved.check.as_deref(), Some("true"));
        assert!(saved.fleets.iter().flat_map(|f| &f.agents).all(|a| a.check.is_none()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn sleep_keeps_the_row_and_wake_brings_the_agent_back() {
        let base = project("sleep");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);
        report(&mut app, "a", "idle");
        let first_pid = app.agents[0].session.pid();

        app.toggle_sleep();
        app.poll_states();

        assert_eq!(app.agents[0].state(), AgentState::Sleeping);
        assert!(card::is_asleep(&base, "a"));
        assert_eq!(app.display, vec![0], "a sleeping agent keeps its place");
        assert!(app.needs_you().is_empty() && app.ready().is_empty(), "asleep asks nothing of you");

        app.toggle_sleep();
        app.poll_states();

        assert!(app.alert.is_none(), "{:?}", app.alert);
        assert_ne!(app.agents[0].state(), AgentState::Sleeping);
        assert_ne!(app.agents[0].session.pid(), first_pid, "wake starts a new process");
        assert!(!card::is_asleep(&base, "a"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_working_agent_is_not_put_to_sleep() {
        let base = project("sleep-busy");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);
        report(&mut app, "a", "running");

        app.toggle_sleep();

        assert_ne!(app.agents[0].state(), AgentState::Sleeping);
        assert!(app.alert.as_deref().is_some_and(|a| a.contains("still working")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn waking_refuses_when_the_worktree_is_gone() {
        let base = project("sleep-gone");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);
        report(&mut app, "a", "idle");
        app.toggle_sleep();
        std::fs::remove_dir_all(&app.agents[0].worktree).unwrap();

        app.toggle_sleep();

        assert_eq!(app.agents[0].state(), AgentState::Sleeping, "it must stay asleep, not be recreated");
        assert!(app.alert.as_deref().is_some_and(|a| a.contains("cannot wake")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_reported_session_is_checkpointed_and_a_bad_id_is_refused() {
        let base = project("session");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);
        let id = "0f3a9c2e-1111-4222-8333-444455556666";

        app.apply(Command::Session { name: "a".into(), session_id: id.into() });
        assert_eq!(card::load(&base, "a").and_then(|c| c.session_id).as_deref(), Some(id));

        app.apply(Command::Session { name: "a".into(), session_id: "x; rm -rf ~".into() });
        assert!(failed_because(&app, "doesn't look like one"));
        assert_eq!(app.agents[0].session_id.as_deref(), Some(id), "the good id is kept");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cost_adds_up_across_conversations_and_is_unknown_until_reported() {
        let base = project("cost");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None), shell_agent("b", &base, None)]);
        let cost = |session: &str, usd: f64| Command::Cost { name: "a".into(), session_id: session.into(), usd };
        assert_eq!(app.total_cost_usd(), None, "no report is not the same as zero");

        app.apply(cost("first", 1.00));
        app.apply(cost("first", 1.50));
        app.apply(cost("first", 1.20)); // a stale tick must not lower the total
        app.apply(cost("second", 0.25)); // a restarted conversation counts on top

        assert_eq!(app.agents[0].cost_usd(), Some(1.75));
        assert_eq!(app.agents[1].cost_usd(), None);
        assert_eq!(app.total_cost_usd(), Some(1.75));
        assert!(app.bus.is_empty(), "cost ticks stay out of the bus log");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn send_to_unknown_agent_is_logged_as_failed() {
        let (mut app, base) = empty_app("send");

        app.apply(Command::Send { to: "ghost".into(), text: "hi".into() });

        assert!(matches!(app.bus.back(), Some(BusEvent::Failed(_, why)) if why.contains("ghost")));
        assert!(app.alert.as_deref().is_some_and(|s| s.contains("ghost")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn broadcast_names_the_targets_it_could_not_reach() {
        let (mut app, base) = empty_app("cast");

        app.apply(Command::Broadcast {
            to: vec!["a".into(), "b".into()],
            all: false,
            text: "x".into(),
        });

        assert!(matches!(app.bus.back(), Some(BusEvent::Failed(_, why)) if why.contains("a, b")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn spawn_failure_is_logged_not_swallowed() {
        let (mut app, base) = empty_app("spawn");

        app.apply(Command::Spawn {
            name: "w".into(),
            harness: Some("shell".into()),
            task: None,
            description: None,
            fleet: None,
            repo: Some(base.join("not-a-repo").display().to_string()),
        });

        assert!(matches!(app.bus.back(), Some(BusEvent::Failed(Command::Spawn { .. }, _))));
        assert!(app.fleets.is_empty(), "a failed spawn must not leave an empty fleet behind");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn invalid_bus_line_is_recorded() {
        let (mut app, base) = empty_app("invalid");

        app.report_invalid("not json".into());

        assert!(matches!(app.bus.back(), Some(BusEvent::Invalid(l)) if l == "not json"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
