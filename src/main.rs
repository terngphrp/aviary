//! Aviary v0.1 — walking skeleton.
//!
//! Launches every agent in `aviary.toml` in its own git worktree + PTY, shows a
//! fleet overview, and lets you zoom into one agent and drive it live.
//!
//! Usage:
//!   aviary [--config <path>]            run the TUI (default ./aviary.toml)
//!   aviary --dry-run [secs] [--config <path>]   headless: spawn, capture, report
//!
//! Keys (overview): ↑↓/Tab switch · Enter/z zoom · Ctrl+Q quit
//! Keys (zoom):     Ctrl+B overview · Ctrl+Q quit · all other keys → agent

use std::{path::PathBuf, time::Duration};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;

use aviary::{app::App, config::Config, keys::encode_key, ui};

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
                let secs = argv
                    .get(i + 1)
                    .and_then(|s| s.parse::<u64>().ok());
                if let Some(s) = secs {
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
        // Display (not Debug) so multi-line errors read cleanly.
        eprintln!("aviary: {e}");
        std::process::exit(1);
    }
}

fn run() -> aviary::Result<()> {
    let args = parse_args();
    let cfg = Config::load(&args.config)?;

    preflight(&cfg)?;

    if let Some(secs) = args.dry_run {
        return run_dry(&cfg, secs);
    }

    let mut terminal = ratatui::init();
    let result = run_tui(&mut terminal, &cfg);
    ratatui::restore();
    result
}

/// Validate repos before entering the alt-screen, so config mistakes print a
/// readable error instead of flickering through ratatui's restore.
fn preflight(cfg: &Config) -> aviary::Result<()> {
    for a in &cfg.agents {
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
                 Edit aviary.toml and set `repo` to a real git repo path \
                 (the example uses a placeholder).",
                a.name, a.repo
            )
            .into());
        }
    }
    Ok(())
}

fn run_tui(terminal: &mut ratatui::DefaultTerminal, cfg: &Config) -> aviary::Result<()> {
    let base = std::env::current_dir()?;
    let size = terminal.size()?;
    let full = Rect::new(0, 0, size.width, size.height);
    let (spawn_cols, spawn_rows) = ui::inner(ui::layout(full, true).main);

    let mut app = App::launch(cfg, &base, spawn_cols, spawn_rows)?;

    loop {
        let size = terminal.size()?;
        let full = Rect::new(0, 0, size.width, size.height);
        let (cols, rows) = ui::inner(ui::layout(full, app.zoomed).main);
        app.sync_focused_size(cols, rows);

        terminal.draw(|f| ui::render(f, &app))?;

        if event::poll(Duration::from_millis(10))? {
            if let Event::Key(key) = event::read()? {
                if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
                    continue;
                }
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

                // Global quit.
                if ctrl && key.code == KeyCode::Char('q') {
                    return Ok(());
                }

                if app.zoomed {
                    if ctrl && key.code == KeyCode::Char('b') {
                        app.zoomed = false;
                    } else if let Some(bytes) = encode_key(key.code, key.modifiers) {
                        app.send_to_focused(bytes);
                    }
                } else {
                    match key.code {
                        KeyCode::Tab | KeyCode::Down | KeyCode::Char('j') => app.focus_next(),
                        KeyCode::BackTab | KeyCode::Up | KeyCode::Char('k') => app.focus_prev(),
                        KeyCode::Enter | KeyCode::Char('z') => app.zoomed = true,
                        _ => {}
                    }
                }
            }
        }
    }
    // App drops here -> every PtySession Drop kills its child (no orphans).
}

/// Headless integration check: spawn the whole fleet, let it render, dump what
/// each agent's vt100 buffer captured, then report. Proves everything except
/// ratatui visual fidelity without needing a TTY.
fn run_dry(cfg: &Config, secs: u64) -> aviary::Result<()> {
    let base = std::env::current_dir()?;
    let app = App::launch(cfg, &base, 80, 24)?;
    eprintln!("dry-run: launched {} agent(s), waiting {secs}s…", app.agents.len());
    std::thread::sleep(Duration::from_secs(secs));

    for a in &app.agents {
        eprintln!("\n── {} ({}) · {} · pid {:?} ──", a.name, a.harness, a.status(), a.session.pid());
        eprintln!("   worktree: {}", a.worktree.display());
        let (rows, bytes) = a.session.with_screen(|s| {
            let c = s.contents();
            let n = c.lines().filter(|l| !l.trim().is_empty()).count();
            (n, c.len())
        });
        eprintln!("   captured: {rows} non-empty rows, {bytes} bytes");
        a.session.with_screen(|s| {
            for line in s.contents().lines().filter(|l| !l.trim().is_empty()).take(6) {
                eprintln!("   │{line}");
            }
        });
    }
    eprintln!("\ndry-run: killing fleet (Drop guard)…");
    Ok(()) // App drops -> children killed
}
