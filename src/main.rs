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

use std::{path::PathBuf, time::Duration};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;

use aviary::{
    app::{App, View},
    config::Config,
    grid::Dir,
    keys::encode_key,
    ui,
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
         Create aviary.toml here (see aviary.example.toml) or pass --config <path>.",
        given.display()
    )
    .into())
}

fn run() -> aviary::Result<()> {
    let args = parse_args();
    let cfg_path = resolve_config(&args.config)?;
    let cfg = Config::load(&cfg_path)?;
    preflight(&cfg)?;

    if let Some(secs) = args.dry_run {
        return run_dry(&cfg, secs);
    }

    let mut terminal = ratatui::init();
    let result = run_tui(&mut terminal, &cfg);
    ratatui::restore();
    result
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

fn run_tui(terminal: &mut ratatui::DefaultTerminal, cfg: &Config) -> aviary::Result<()> {
    let base = std::env::current_dir()?;
    let size = terminal.size()?;
    let area = Rect::new(0, 0, size.width, size.height);
    let (body, _, _) = ui::chrome(area, false);
    let (spawn_cols, spawn_rows) = ui::inner(body);

    let mut app = App::launch(cfg, &base, spawn_cols, spawn_rows)?;

    loop {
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

    match app.view {
        View::Sidebar => match key.code {
            KeyCode::Down | KeyCode::Tab | KeyCode::Char('j') => app.focus_next(),
            KeyCode::Up | KeyCode::BackTab | KeyCode::Char('k') => app.focus_prev(),
            KeyCode::Char(' ') => app.toggle_select(),
            KeyCode::Char('a') => app.select_focused_fleet(),
            KeyCode::Char('n') => app.naming = Some(String::new()),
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

/// Headless integration check: spawn the whole fleet, capture, report, kill.
fn run_dry(cfg: &Config, secs: u64) -> aviary::Result<()> {
    let base = std::env::current_dir()?;
    let app = App::launch(cfg, &base, 80, 24)?;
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
