//! Aviary v0.2 — fleets, adaptive grid, multi-select broadcast.
//!
//! Launches every agent in `aviary.toml` (grouped into fleets) in its own git
//! worktree + PTY. Two views:
//!   - Sidebar: fleet-grouped list (with descriptions) + a preview of the focused agent
//!   - Grid:    a tile per shown agent (the selection, or the focused agent)
//!
//! Usage:
//!   aviary [--config <path>]
//!   aviary --dry-run [secs] [--config <path>]
//!
//! Sidebar keys: ↑↓/Tab focus · Space select · f select-fleet · g/Enter grid
//!               · b broadcast-to-selected · Esc clear selection · Ctrl+Q quit
//! Grid keys:    Ctrl+O cycle pane · Ctrl+B back · Ctrl+Q quit · all else → active agent
//! Broadcast:    type · Enter send (+CR) to selected · Esc cancel

use std::{io::IsTerminal, path::PathBuf, time::Duration};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;

use std::collections::HashSet;

use aviary::{
    app::{App, View},
    config::{AgentConfig, Config, FleetConfig},
    control::Inbound,
    grid::Dir,
    keys::encode_key,
    planner, ui,
};

struct Args {
    config: PathBuf,
    dry_run: Option<u64>,
}

fn parse_args() -> Args {
    let mut config = PathBuf::from("aviary.toml");
    let mut dry_run = None;
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--config" => {
                if let Some(p) = argv.get(i + 1) {
                    config = PathBuf::from(p);
                    i += 1;
                }
            }
            "--dry-run" => {
                if let Some(s) = argv.get(i + 1).and_then(|s| s.parse::<u64>().ok()) {
                    dry_run = Some(s);
                    i += 1;
                } else {
                    dry_run = Some(3);
                }
            }
            _ => {}
        }
        i += 1;
    }
    Args { config, dry_run }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("aviary: {e}");
        std::process::exit(1);
    }
}

/// Resolve which config to load: the given path if it exists, else fall back to
/// ~/.config/aviary/aviary.toml so `aviary` can be run from anywhere.
fn resolve_config(given: &std::path::Path) -> aviary::Result<PathBuf> {
    if given.exists() {
        return Ok(given.to_path_buf());
    }
    if let Some(home) = std::env::var_os("HOME") {
        let fallback = PathBuf::from(home).join(".config/aviary/aviary.toml");
        if fallback.exists() {
            return Ok(fallback);
        }
    }
    Err(format!(
        "no config found: '{}' (and no ~/.config/aviary/aviary.toml).\n\
         To dev right here with no config, let claude split the work into a fleet:\n    \
         aviary plan \"<what to build>\"\n\
         Or define a fixed fleet: create aviary.toml (see aviary.example.toml) or pass --config <path>.",
        given.display()
    )
    .into())
}

fn run() -> aviary::Result<()> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match argv.first().map(String::as_str) {
        Some("plan") => return run_plan(&argv[1..]),
        Some("ctl") => return run_ctl(&argv[1..]),
        Some("harvest") => return aviary::harvest::run_harvest(&argv[1..]),
        Some("clean") => return aviary::clean::run_clean(&argv[1..]),
        Some("guard") => return aviary::guard::run_guard(&argv[1..]),
        Some("statusline") => return aviary::statusline::run(&argv[1..], &ctl_base()),
        _ => {}
    }

    let args = parse_args();
    // With a config, load it. Without one, fall back to a single default agent in
    // the current repo so `aviary` "just opens a pane" — then add more with `n` /
    // `aviary ctl spawn`. Outside a git repo we can't cut a worktree, so keep the
    // explanatory no-config error instead.
    let (cfg, cfg_path) = match resolve_config(&args.config) {
        Ok(path) => (Config::load(&path)?, Some(path)),
        Err(e) => {
            // An explicit --config that failed to load is a real error — don't
            // silently fall back to a default fleet.
            if args.config != std::path::Path::new("aviary.toml") {
                return Err(e);
            }
            let here = std::env::current_dir()?;
            if is_git_repo(&here) {
                (default_config(&here), None)
            } else {
                // Not a git repo AND no config → the real blocker is the repo, not
                // the config. aviary isolates each agent in a git worktree, so it
                // must run inside one. Make that explicit.
                return Err(format!(
                    "not a git repository: '{}'.\n\
                     aviary runs inside a git repo — it isolates each agent in its own git worktree.\n  \
                     • cd into a git repo, then `aviary` (scratch shell) or `aviary plan \"<work>\"`\n  \
                     • or `git init` here first\n  \
                     • or target a repo from elsewhere: `aviary --config <path>` (use absolute `repo` paths)",
                    here.display()
                )
                .into());
            }
        }
    };
    preflight(&cfg)?;

    if let Some(secs) = args.dry_run {
        return run_dry(&cfg, secs);
    }

    let mut terminal = ratatui::init();
    let result = run_tui(&mut terminal, &cfg, false, cfg_path);
    ratatui::restore();
    result
}

/// Is `dir` inside a git work tree? (Used to decide whether bare `aviary` can
/// fall back to a default single-agent fleet there.)
fn is_git_repo(dir: &std::path::Path) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// The no-config fallback: one plain **shell** rooted at the current repo — a free
/// scratch pane, no agent (and no tokens) until you ask for one. Add claude/grok/kimi
/// agents with `n` / `aviary ctl spawn`; `w` persists the result to `aviary.toml`.
fn default_config(base: &std::path::Path) -> Config {
    Config {
        fleets: vec![FleetConfig {
            name: "default".to_string(),
            description: Some("ad-hoc cockpit (no aviary.toml)".to_string()),
            agents: vec![AgentConfig {
                name: "shell".to_string(),
                harness: "shell".to_string(),
                description: Some("scratch shell — add agents with n / aviary ctl spawn".to_string()),
                task: None,
                repo: base.display().to_string(),
                check: None,
            }],
        }],
        check: None,
    }
}

/// Validate repos before entering the alt-screen.
fn preflight(cfg: &Config) -> aviary::Result<()> {
    for f in &cfg.fleets {
        for a in &f.agents {
            let repo = std::path::Path::new(&a.repo);
            let ok = repo.is_dir()
                && std::process::Command::new("git")
                    .arg("-C")
                    .arg(repo)
                    .args(["rev-parse", "--is-inside-work-tree"])
                    .output()
                    .map(|o| o.status.success())
                    .unwrap_or(false);
            if !ok {
                return Err(format!(
                    "agent '{}': repo '{}' is not a git repository.\n\
                     Edit aviary.toml and set `repo` to a real git repo path.",
                    a.name, a.repo
                )
                .into());
            }
        }
    }
    Ok(())
}

fn run_tui(
    terminal: &mut ratatui::DefaultTerminal,
    cfg: &Config,
    grid_all: bool,
    config_path: Option<PathBuf>,
) -> aviary::Result<()> {
    let base = std::env::current_dir()?;
    let size = terminal.size()?;
    let area = Rect::new(0, 0, size.width, size.height);
    let (body, _, _) = ui::chrome(area, false);
    let (spawn_cols, spawn_rows) = ui::inner(body);

    // Inbound control channel (`aviary ctl ...` / the bus). Opened before the
    // agents launch so their first state hooks aren't missed.
    let mut control = aviary::control::ControlTail::open(&base)?;

    let mut app = App::launch(cfg, &base, spawn_cols, spawn_rows, config_path)?;
    if grid_all {
        // `aviary plan` opens straight into a tile-per-task grid.
        app.select_all();
        app.enter_grid();
    }

    loop {
        for inbound in control.poll() {
            match inbound {
                Inbound::Command(cmd) => app.apply(cmd),
                Inbound::Invalid(line) => app.report_invalid(line),
            }
        }
        app.poll_states();
        sync_sizes(&mut app, terminal.size()?);
        terminal.draw(|f| ui::render(f, &app))?;

        if event::poll(Duration::from_millis(10))? {
            if let Event::Key(key) = event::read()? {
                if (key.kind == KeyEventKind::Press || key.kind == KeyEventKind::Repeat)
                    && handle_key(&mut app, key)
                {
                    return Ok(());
                }
            }
        }
    }
}

/// Resize the PTYs that are currently shown to match their rendered panes.
fn sync_sizes(app: &mut App, size: ratatui::layout::Size) {
    let area = Rect::new(0, 0, size.width, size.height);
    let (body, _, _) = ui::chrome(area, app.input_active());
    match app.view {
        View::Sidebar => {
            let (_, preview) = ui::sidebar_split(body);
            let (c, r) = ui::inner(preview);
            let idx = app.focused;
            app.resize_agent(idx, c, r);
        }
        View::Grid => {
            let set = app.grid_set();
            let rects = ui::grid_rects(body, set.len());
            for (&rect, &idx) in rects.iter().zip(&set) {
                let (c, r) = ui::inner(rect);
                app.resize_agent(idx, c, r);
            }
        }
    }
}

/// Returns true when aviary should quit.
fn handle_key(app: &mut App, key: KeyEvent) -> bool {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

    // Global safety quit (works everywhere, incl. while driving an agent).
    if ctrl && key.code == KeyCode::Char('q') {
        return true;
    }

    // A failure stays on screen until acknowledged; Esc does that and nothing else.
    if app.alert.is_some() && key.code == KeyCode::Esc {
        app.alert = None;
        return false;
    }

    // Any keypress dismisses a transient status (e.g. the "saved layout" toast).
    app.status = None;

    // Naming a new group.
    if let Some(buf) = app.naming.as_mut() {
        match key.code {
            KeyCode::Esc => app.naming = None,
            KeyCode::Enter => {
                let name = buf.clone();
                app.naming = None;
                app.group_selected(name);
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) if !ctrl => buf.push(c),
            _ => {}
        }
        return false;
    }

    // Composing a broadcast line.
    if let Some(buf) = app.broadcast.as_mut() {
        match key.code {
            KeyCode::Esc => app.broadcast = None,
            KeyCode::Enter => {
                let line = buf.clone();
                app.broadcast = None;
                app.broadcast_line(&line);
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) if !ctrl => buf.push(c),
            _ => {}
        }
        return false;
    }

    // Scroll the pane in view through its history — except while driving, when
    // every key belongs to the agent.
    let driving = app.view == View::Grid && app.grid_drive;
    if !driving {
        match key.code {
            KeyCode::PageUp => return scrolled(app, SCROLL_STEP),
            KeyCode::PageDown => return scrolled(app, -SCROLL_STEP),
            _ => {}
        }
    }

    match app.view {
        View::Sidebar => match key.code {
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => app.focus_next(),
            KeyCode::Char('z') => app.toggle_sleep(),
            KeyCode::Char('v') => app.check_focused(),
            KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => app.focus_prev(),
            KeyCode::Char(' ') => app.toggle_select(),
            KeyCode::Char('a') => app.select_focused_fleet(),
            KeyCode::Char('n') => app.naming = Some(String::new()),
            KeyCode::Char('w') => app.save_layout(),
            KeyCode::Char('c') => app.toggle_changelog(),
            KeyCode::Enter => app.enter_grid(),
            KeyCode::Char('b') => app.broadcast = Some(String::new()),
            KeyCode::Esc => {
                if app.changelog.is_some() {
                    app.changelog = None;
                } else {
                    app.clear_selection();
                }
            }
            _ => {}
        },
        View::Grid if app.grid_drive => match key.code {
            KeyCode::Esc => app.grid_drive = false, // back to NAV
            _ => {
                if let Some(idx) = app.grid_active_agent() {
                    if let Some(bytes) = encode_key(key.code, key.modifiers) {
                        app.send_to(idx, bytes);
                    }
                }
            }
        },
        View::Grid => match key.code {
            // Spatial pane navigation.
            KeyCode::Left | KeyCode::Char('h') => app.grid_move(Dir::Left),
            KeyCode::Right | KeyCode::Char('l') => app.grid_move(Dir::Right),
            KeyCode::Up | KeyCode::Char('k') => app.grid_move(Dir::Up),
            KeyCode::Down | KeyCode::Char('j') => app.grid_move(Dir::Down),
            // Linear cycle as a fallback.
            KeyCode::Tab => app.grid_cycle(true),
            KeyCode::BackTab => app.grid_cycle(false),
            KeyCode::Char(d @ '1'..='9') => app.grid_select(d as usize - '1' as usize),
            KeyCode::Enter | KeyCode::Char('i') => app.grid_drive = true,
            KeyCode::Char('b') => app.broadcast = Some(String::new()),
            KeyCode::Esc => app.view = View::Sidebar,
            _ => {}
        },
    }
    false
}

/// Rows moved per PgUp/PgDn.
const SCROLL_STEP: isize = 10;

fn scrolled(app: &mut App, rows: isize) -> bool {
    app.scroll_view(rows);
    false
}

/// `aviary plan "<work>"` — claude decomposes the work into parallel sub-tasks,
/// then we spawn one agent (pane) per task and open the cockpit.
fn run_plan(rest: &[String]) -> aviary::Result<()> {
    let mut work = String::new();
    let mut repo = std::env::current_dir()?;
    let mut harness = "claude".to_string();
    let mut from: Option<PathBuf> = None;
    let mut dry_plan = false;
    let mut clarify = None; // None = auto (interview iff interactive TTY)

    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--repo" => {
                if let Some(p) = rest.get(i + 1) {
                    repo = PathBuf::from(p);
                    i += 1;
                }
            }
            "--harness" => {
                if let Some(h) = rest.get(i + 1) {
                    harness = h.clone();
                    i += 1;
                }
            }
            "--from" => {
                if let Some(f) = rest.get(i + 1) {
                    from = Some(PathBuf::from(f));
                    i += 1;
                }
            }
            "--dry-plan" => dry_plan = true,
            "--clarify" => clarify = Some(true),
            "--no-clarify" => clarify = Some(false),
            s if !s.starts_with("--") => {
                if !work.is_empty() {
                    work.push(' ');
                }
                work.push_str(s);
            }
            _ => {}
        }
        i += 1;
    }

    let tasks = if let Some(f) = &from {
        let txt = std::fs::read_to_string(f).map_err(|e| format!("read {}: {e}", f.display()))?;
        planner::parse_tasks(&txt)?
    } else {
        if work.trim().is_empty() {
            return Err("usage: aviary plan \"<work>\" [--repo P] [--harness H] [--from F] [--dry-plan] [--clarify|--no-clarify]".into());
        }
        // Interview-before-decompose when a human is at the terminal (so claude can
        // read the code + ask what we actually want first). Skipped for --dry-plan,
        // when not a TTY (scripted / the aviary-dev skill), or with --no-clarify;
        // forced on with --clarify.
        let interview = clarify.unwrap_or_else(|| !dry_plan && std::io::stdin().is_terminal());
        if interview {
            planner::clarify_and_plan(&work, &repo)?
        } else {
            eprintln!("🪶 planning with claude…");
            planner::plan(&work, &repo)?
        }
    };

    if dry_plan {
        for t in &tasks {
            eprintln!("• {} — {}\n    {}", t.name, t.description, t.task);
        }
        eprintln!("\n({} task(s))", tasks.len());
        return Ok(());
    }

    // One agent per task, in its own worktree/pane.
    let mut used = HashSet::new();
    let agents: Vec<AgentConfig> = tasks
        .iter()
        .map(|t| AgentConfig {
            name: unique_slug(&t.name, &mut used),
            harness: t.harness.clone().unwrap_or_else(|| harness.clone()),
            description: Some(t.description.clone()),
            task: Some(t.task.clone()),
            repo: repo.display().to_string(),
            check: None,
        })
        .collect();
    let fleet_desc = if work.trim().is_empty() {
        "planned tasks".to_string()
    } else {
        work.clone()
    };
    let cfg = Config {
        fleets: vec![FleetConfig {
            name: "plan".to_string(),
            description: Some(fleet_desc),
            agents,
        }],
        // A planned fleet has no config of its own; borrow the check from an
        // aviary.toml sitting in this directory, if there is one.
        check: Config::default_check(std::path::Path::new("aviary.toml")),
    };

    preflight(&cfg)?;
    let mut terminal = ratatui::init();
    // `plan` fleets are in-memory; save_layout falls back to <cwd>/aviary.toml.
    let result = run_tui(&mut terminal, &cfg, true, None);
    ratatui::restore();
    result
}

/// kebab-case, filesystem-safe, unique.
fn unique_slug(raw: &str, used: &mut HashSet<String>) -> String {
    let mut base: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while base.contains("--") {
        base = base.replace("--", "-");
    }
    let base = base.trim_matches('-').to_string();
    let base = if base.is_empty() { "task".to_string() } else { base };
    let mut name = base.clone();
    let mut n = 2;
    while !used.insert(name.clone()) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

/// `aviary ctl <cmd> [--flags]` — append a command to the running cockpit's bus.
/// Resolve the project root that holds `.aviary/` for `aviary ctl`. Uses git's
/// common dir so a hook firing inside an agent's worktree still appends to the
/// MAIN repo's control file (where the cockpit is listening), not the worktree's.
fn ctl_base() -> PathBuf {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output();
    if let Ok(o) = out {
        if o.status.success() {
            let common = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim().to_string());
            // <root>/.git -> <root>; otherwise use what git gave us.
            if common.file_name().is_some_and(|n| n == ".git") {
                if let Some(root) = common.parent() {
                    return root.to_path_buf();
                }
            }
            return common;
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn run_ctl(rest: &[String]) -> aviary::Result<()> {
    const USAGE: &str =
        "usage: aviary ctl <spawn|send|broadcast|note|state|kill|session> [--flags]\n  \
         spawn --name X [--harness claude] [--task ..] [--desc ..] [--fleet ..] [--repo ..]\n  \
         send --to X --text ..\n  broadcast (--to a,b | --all) --text ..\n  \
         note --name X --desc ..\n  state --name X --state running|blocked|idle|quiet|done|error\n  kill --name X";
    let cmd = rest.first().ok_or(USAGE)?.as_str();
    let flags = parse_flags(&rest[1..]);
    let get = |k: &str| flags.get(k).cloned();
    let req = |k: &str| get(k).ok_or_else(|| format!("ctl {cmd}: missing --{k}\n{USAGE}"));

    let mut obj = serde_json::Map::new();
    obj.insert("cmd".into(), serde_json::Value::String(cmd.to_string()));
    match cmd {
        "spawn" => {
            obj.insert("name".into(), req("name")?.into());
            for (flag, key) in [
                ("harness", "harness"),
                ("task", "task"),
                ("desc", "description"),
                ("fleet", "fleet"),
                ("repo", "repo"),
            ] {
                if let Some(v) = get(flag) {
                    obj.insert(key.into(), v.into());
                }
            }
        }
        "send" => {
            obj.insert("to".into(), req("to")?.into());
            obj.insert("text".into(), req("text")?.into());
        }
        "broadcast" => {
            if flags.contains_key("all") {
                obj.insert("all".into(), true.into());
            } else {
                let to: Vec<serde_json::Value> = req("to")?
                    .split(',')
                    .map(|s| s.trim().to_string().into())
                    .collect();
                obj.insert("to".into(), to.into());
            }
            obj.insert("text".into(), req("text")?.into());
        }
        "note" => {
            obj.insert("name".into(), req("name")?.into());
            obj.insert("description".into(), req("desc")?.into());
        }
        "state" => {
            obj.insert("name".into(), req("name")?.into());
            obj.insert("state".into(), req("state")?.into());
        }
        "kill" => {
            obj.insert("name".into(), req("name")?.into());
        }
        // Called from the agent's SessionStart hook, which pipes its payload in.
        "session" => {
            let mut payload = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut payload)?;
            let session_id = serde_json::from_str::<serde_json::Value>(&payload)
                .ok()
                .and_then(|v| v["session_id"].as_str().map(str::to_string))
                .ok_or("ctl session: expected a hook payload with `session_id` on stdin")?;
            obj.insert("name".into(), req("name")?.into());
            obj.insert("session_id".into(), session_id.into());
        }
        other => return Err(format!("unknown ctl command '{other}'\n{USAGE}").into()),
    }

    let line = serde_json::to_string(&serde_json::Value::Object(obj))?;
    let base = ctl_base();
    aviary::control::append(&base, &line)?;
    eprintln!("aviary ctl: {cmd} → {}", aviary::control::control_path(&base).display());
    Ok(())
}

/// Parse `--key value` / `--flag` into a map (bool flags map to "true").
fn parse_flags(args: &[String]) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let mut i = 0;
    while i < args.len() {
        if let Some(key) = args[i].strip_prefix("--") {
            match args.get(i + 1) {
                Some(v) if !v.starts_with("--") => {
                    map.insert(key.to_string(), v.clone());
                    i += 1;
                }
                _ => {
                    map.insert(key.to_string(), "true".to_string());
                }
            }
        }
        i += 1;
    }
    map
}

/// Headless integration check: spawn the whole fleet, capture, report, kill.
fn run_dry(cfg: &Config, secs: u64) -> aviary::Result<()> {
    let base = std::env::current_dir()?;
    let app = App::launch(cfg, &base, 80, 24, None)?;
    eprintln!(
        "dry-run: launched {} agent(s) across {} fleet(s), waiting {secs}s…",
        app.agents.len(),
        app.fleets.len()
    );
    std::thread::sleep(Duration::from_secs(secs));

    for fleet in &app.fleets {
        eprintln!(
            "\n▸ fleet {}{}",
            fleet.name,
            fleet
                .description
                .as_ref()
                .map(|d| format!(" — {d}"))
                .unwrap_or_default()
        );
        for &idx in &fleet.members {
            let a = &app.agents[idx];
            let rows = a.session.with_screen(|s| {
                s.contents().lines().filter(|l| !l.trim().is_empty()).count()
            });
            eprintln!(
                "  {} ({}) · {} · pid {:?} · {} rows · {}",
                a.name,
                a.harness,
                a.state().label(),
                a.session.pid(),
                rows,
                a.worktree.display()
            );
        }
    }
    eprintln!("\ndry-run: killing fleet (Drop guard)…");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_app(tag: &str) -> (App, PathBuf) {
        let base = std::env::temp_dir().join(format!("aviary-keys-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let cfg = Config { fleets: vec![], check: None };
        (App::launch(&cfg, &base, 80, 24, None).unwrap(), base)
    }

    fn press(app: &mut App, code: KeyCode) -> bool {
        handle_key(app, KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn only_ctrl_q_quits() {
        let (mut app, base) = empty_app("quit");

        assert!(!press(&mut app, KeyCode::Char('q')), "plain q must stay available to agents");
        assert!(handle_key(&mut app, KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_alert_survives_other_keys_and_is_dismissed_by_esc_alone() {
        let (mut app, base) = empty_app("alert");
        app.alert = Some("check failed".into());
        app.view = View::Grid;

        press(&mut app, KeyCode::Down);
        assert!(app.alert.is_some(), "an unacknowledged failure must not vanish on a keypress");

        press(&mut app, KeyCode::Esc);
        assert!(app.alert.is_none());
        assert!(app.view == View::Grid, "the dismissing Esc must not also leave the grid");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_status_toast_clears_on_the_next_key() {
        let (mut app, base) = empty_app("toast");
        app.status = Some("saved layout".into());

        press(&mut app, KeyCode::Down);

        assert!(app.status.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn typing_a_group_name_goes_to_the_name_not_to_shortcuts() {
        let (mut app, base) = empty_app("naming");

        press(&mut app, KeyCode::Char('n'));
        for c in "zvb".chars() {
            press(&mut app, KeyCode::Char(c));
        }

        assert_eq!(app.naming.as_deref(), Some("zvb"));
        assert!(app.broadcast.is_none(), "'b' must not have opened the broadcast line");
        press(&mut app, KeyCode::Esc);
        assert!(app.naming.is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn slugs_are_filesystem_safe_and_unique() {
        let mut used = HashSet::new();

        assert_eq!(unique_slug("Fix: the ../auth bug!", &mut used), "fix-the-auth-bug");
        assert_eq!(unique_slug("fix the auth bug", &mut used), "fix-the-auth-bug-2");
        assert_eq!(unique_slug("///", &mut used), "task");
    }
}
