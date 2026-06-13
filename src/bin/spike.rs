//! Aviary v0.0 spike — make-or-break feasibility test.
//!
//! Proves a full-screen agent TUI (claude/kimi/grok) renders correctly inside a
//! ratatui pane via tui-term + portable-pty + vt100. If render is clean and keys
//! reach the agent and resize works, the "embed + watch" premise holds and we
//! proceed to v0.1. If it garbles badly, we fall back to the attach-out model
//! (ADR-001).
//!
//! Usage:  aviary-spike [claude|kimi|grok|shell] [extra args...]
//!   - Ctrl+Q quits aviary (everything else is forwarded to the agent).

use std::{
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, RwLock,
    },
    time::Duration,
};

use bytes::Bytes;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use portable_pty::{CommandBuilder, NativePtySystem, PtySize, PtySystem};
use ratatui::{
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    DefaultTerminal, Frame,
};
use tui_term::widget::PseudoTerminal;
use vt100::Screen;

/// Rows consumed by chrome: 1 status bar + 2 block borders.
const CHROME_ROWS: u16 = 3;
/// Cols consumed by chrome: 2 block borders.
const CHROME_COLS: u16 = 2;

fn inner_dims(cols: u16, rows: u16) -> (u16, u16) {
    let c = cols.saturating_sub(CHROME_COLS).max(1);
    let r = rows.saturating_sub(CHROME_ROWS).max(1);
    (c, r)
}

fn build_command(agent: &str, extra: &[String]) -> CommandBuilder {
    // Map friendly name -> binary. "shell" is the control case (proves the
    // pipeline itself before blaming the agent).
    let prog = match agent {
        "shell" => std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into()),
        other => other.to_string(),
    };
    let mut cmd = CommandBuilder::new(prog);
    // Interactive shell so the control case actually shows a prompt.
    if agent == "shell" {
        cmd.arg("-i");
    }
    for a in extra {
        cmd.arg(a);
    }
    // Propagate the parent environment explicitly so PATH/HOME/node resolve,
    // then force a true-color-capable TERM (agents probe TERM + COLORTERM).
    for (k, v) in std::env::vars() {
        cmd.env(k, v);
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if let Ok(cwd) = std::env::current_dir() {
        cmd.cwd(cwd);
    }
    cmd
}

/// Encode a key press into the bytes a PTY application expects.
/// Returns None for keys we don't forward.
fn encode_key(code: KeyCode, mods: KeyModifiers) -> Option<Vec<u8>> {
    let alt = mods.contains(KeyModifiers::ALT);
    let ctrl = mods.contains(KeyModifiers::CONTROL);

    let mut bytes: Vec<u8> = match code {
        KeyCode::Char(c) => {
            if ctrl && c.is_ascii_alphabetic() {
                // Ctrl+A..Z -> 0x01..0x1A
                vec![(c.to_ascii_uppercase() as u8) - 0x40]
            } else if ctrl {
                match c {
                    ' ' => vec![0x00],
                    '[' => vec![0x1b],
                    '\\' => vec![0x1c],
                    ']' => vec![0x1d],
                    _ => c.to_string().into_bytes(),
                }
            } else {
                c.to_string().into_bytes()
            }
        }
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => vec![0x1b, b'[', b'Z'],
        KeyCode::Esc => vec![0x1b],
        KeyCode::Up => vec![0x1b, b'[', b'A'],
        KeyCode::Down => vec![0x1b, b'[', b'B'],
        KeyCode::Right => vec![0x1b, b'[', b'C'],
        KeyCode::Left => vec![0x1b, b'[', b'D'],
        KeyCode::Home => vec![0x1b, b'[', b'H'],
        KeyCode::End => vec![0x1b, b'[', b'F'],
        KeyCode::PageUp => vec![0x1b, b'[', b'5', b'~'],
        KeyCode::PageDown => vec![0x1b, b'[', b'6', b'~'],
        KeyCode::Delete => vec![0x1b, b'[', b'3', b'~'],
        KeyCode::Insert => vec![0x1b, b'[', b'2', b'~'],
        KeyCode::F(n) => match n {
            1 => vec![0x1b, b'O', b'P'],
            2 => vec![0x1b, b'O', b'Q'],
            3 => vec![0x1b, b'O', b'R'],
            4 => vec![0x1b, b'O', b'S'],
            5 => vec![0x1b, b'[', b'1', b'5', b'~'],
            6 => vec![0x1b, b'[', b'1', b'7', b'~'],
            7 => vec![0x1b, b'[', b'1', b'8', b'~'],
            8 => vec![0x1b, b'[', b'1', b'9', b'~'],
            9 => vec![0x1b, b'[', b'2', b'0', b'~'],
            10 => vec![0x1b, b'[', b'2', b'1', b'~'],
            11 => vec![0x1b, b'[', b'2', b'3', b'~'],
            12 => vec![0x1b, b'[', b'2', b'4', b'~'],
            _ => return None,
        },
        _ => return None,
    };

    // Alt is sent as ESC prefix, unless the byte already starts with ESC.
    if alt && bytes.first() != Some(&0x1b) {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Headless capture proof: `aviary-spike --probe <agent> [secs]`.
    // Spawns the agent in an 80x24 PTY, lets it render, and dumps what vt100
    // captured. Verifies the PTY + vt100 half of the pipeline without a TTY.
    if args.first().map(String::as_str) == Some("--probe") {
        let agent = args.get(1).cloned().unwrap_or_else(|| "shell".into());
        let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3);
        return probe(&agent, secs);
    }

    let agent = args
        .first()
        .cloned()
        .unwrap_or_else(|| "claude".to_string());
    let extra: Vec<String> = args.iter().skip(1).cloned().collect();

    let mut terminal = ratatui::init();
    let result = run_app(&mut terminal, &agent, &extra);
    ratatui::restore();
    if let Err(ref e) = result {
        eprintln!("aviary-spike error: {e}");
    } else {
        println!("aviary-spike: exited cleanly (agent: {agent})");
    }
    result
}

/// Headless proof of the PTY + vt100 capture pipeline (no ratatui / no TTY).
fn probe(agent: &str, secs: u64) -> std::io::Result<()> {
    let (cols, rows) = (80u16, 24u16);
    let pty_system = NativePtySystem::default();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(std::io::Error::other)?;

    let cmd = build_command(agent, &[]);
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(std::io::Error::other)?;
    drop(pair.slave);

    let master = pair.master;
    let mut reader = master.try_clone_reader().map_err(std::io::Error::other)?;
    let parser = Arc::new(RwLock::new(vt100::Parser::new(rows, cols, 0)));
    let total_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    {
        let parser = parser.clone();
        let total_bytes = total_bytes.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        total_bytes.fetch_add(n, Ordering::SeqCst);
                        if let Ok(mut p) = parser.write() {
                            p.process(&buf[..n]);
                        }
                    }
                }
            }
        });
    }

    std::thread::sleep(Duration::from_secs(secs));

    let p = parser.read().unwrap();
    let screen = p.screen();
    let bytes = total_bytes.load(Ordering::SeqCst);
    let contents = screen.contents();
    let nonempty = contents.lines().filter(|l| !l.trim().is_empty()).count();
    let (cur_row, cur_col) = screen.cursor_position();
    let alt = screen.alternate_screen();

    eprintln!("── probe: {agent} ({secs}s, {cols}x{rows}) ──");
    eprintln!("bytes read from PTY : {bytes}");
    eprintln!("non-empty screen rows: {nonempty}/{rows}");
    eprintln!("cursor              : row {cur_row}, col {cur_col}");
    eprintln!("alternate screen    : {alt}  (true = full-screen TUI app)");
    eprintln!("── captured vt100 screen ──");
    for line in contents.lines() {
        eprintln!("│{line}");
    }
    eprintln!("── end ──");

    let _ = child.kill();
    let _ = child.wait();

    if bytes == 0 {
        eprintln!("FAIL: agent produced no output (binary missing / crashed?)");
        std::process::exit(1);
    }
    Ok(())
}

fn run_app(
    terminal: &mut DefaultTerminal,
    agent: &str,
    extra: &[String],
) -> std::io::Result<()> {
    let term_size = terminal.size()?;
    let (cols, rows) = inner_dims(term_size.width, term_size.height);

    let pty_system = NativePtySystem::default();
    let pair = pty_system
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(std::io::Error::other)?;

    let cmd = build_command(agent, extra);
    let mut child = pair
        .slave
        .spawn_command(cmd)
        .map_err(std::io::Error::other)?;
    // Close the slave in the parent so EOF propagates when the child exits.
    drop(pair.slave);

    let master = pair.master;
    let mut reader = master.try_clone_reader().map_err(std::io::Error::other)?;
    let mut writer = master.take_writer().map_err(std::io::Error::other)?;

    let parser = Arc::new(RwLock::new(vt100::Parser::new(rows, cols, 0)));
    let child_done = Arc::new(AtomicBool::new(false));

    // Reader thread: PTY -> vt100 parser.
    {
        let parser = parser.clone();
        let child_done = child_done.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break, // EOF or error == agent gone
                    Ok(n) => {
                        if let Ok(mut p) = parser.write() {
                            p.process(&buf[..n]);
                        }
                    }
                }
            }
            child_done.store(true, Ordering::SeqCst);
        });
    }

    // Writer thread: input channel -> PTY.
    let (tx, rx) = mpsc::channel::<Bytes>();
    std::thread::spawn(move || {
        while let Ok(bytes) = rx.recv() {
            if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                break;
            }
        }
    });

    let exit = run_loop(terminal, agent, &parser, &tx, &child_done, &*master);

    // Process hygiene preview: kill the child on the way out, don't orphan it.
    let _ = child.kill();
    let _ = child.wait();
    exit
}

fn run_loop(
    terminal: &mut DefaultTerminal,
    agent: &str,
    parser: &Arc<RwLock<vt100::Parser>>,
    tx: &mpsc::Sender<Bytes>,
    child_done: &Arc<AtomicBool>,
    master: &dyn portable_pty::MasterPty,
) -> std::io::Result<()> {
    loop {
        if child_done.load(Ordering::SeqCst) {
            return Ok(());
        }

        {
            let screen = parser.read().unwrap();
            terminal.draw(|f| ui(f, agent, screen.screen()))?;
        }

        if event::poll(Duration::from_millis(10))? {
            match event::read()? {
                Event::Key(key) => {
                    if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
                        continue;
                    }
                    // Ctrl+Q is the aviary quit key; never forwarded.
                    if key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('q')
                    {
                        return Ok(());
                    }
                    if let Some(bytes) = encode_key(key.code, key.modifiers) {
                        let _ = tx.send(Bytes::from(bytes));
                    }
                }
                Event::Resize(cols, rows) => {
                    let (c, r) = inner_dims(cols, rows);
                    // Resize the real PTY (SIGWINCH) AND the parser screen.
                    let _ = master.resize(PtySize {
                        rows: r,
                        cols: c,
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                    if let Ok(mut p) = parser.write() {
                        p.screen_mut().set_size(r, c);
                    }
                }
                _ => {}
            }
        }
    }
}

fn ui(f: &mut Frame, agent: &str, screen: &Screen) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(f.area());

    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            format!(" aviary-spike · {agent} "),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ));
    let pseudo_term = PseudoTerminal::new(screen).block(block);
    f.render_widget(pseudo_term, chunks[0]);

    let status = Line::from(vec![
        Span::styled(" Ctrl+Q ", Style::default().fg(Color::Black).bg(Color::Cyan)),
        Span::raw(" quit aviary   "),
        Span::styled(
            "(all other keys -> agent)",
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    f.render_widget(Paragraph::new(status), chunks[1]);
}
