//! ratatui rendering: overview (agent list + focused preview) and zoom (full PTY).

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame,
};
use tui_term::widget::PseudoTerminal;

use crate::app::App;

const LIST_WIDTH: u16 = 30;

pub struct Panes {
    pub list: Rect,
    pub main: Rect,
    pub status: Rect,
}

/// Deterministic layout shared by the resize logic (main) and rendering.
pub fn layout(area: Rect, zoomed: bool) -> Panes {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(0), Constraint::Length(1)])
        .split(area);
    let body = rows[0];
    let status = rows[1];

    if zoomed {
        Panes {
            list: Rect::new(area.x, area.y, 0, 0),
            main: body,
            status,
        }
    } else {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(LIST_WIDTH), Constraint::Min(0)])
            .split(body);
        Panes {
            list: cols[0],
            main: cols[1],
            status,
        }
    }
}

/// Content size inside a bordered rect.
pub fn inner(rect: Rect) -> (u16, u16) {
    (
        rect.width.saturating_sub(2).max(1),
        rect.height.saturating_sub(2).max(1),
    )
}

pub fn render(f: &mut Frame, app: &App) {
    let panes = layout(f.area(), app.zoomed);

    if !app.zoomed {
        render_list(f, app, panes.list);
    }
    render_main(f, app, panes.main);
    render_status(f, app, panes.status);
}

fn render_list(f: &mut Frame, app: &App, area: Rect) {
    let items: Vec<ListItem> = app
        .agents
        .iter()
        .map(|a| {
            let (dot, dot_color) = match a.status() {
                "running" => ("●", Color::Green),
                _ => ("○", Color::DarkGray),
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {dot} "), Style::default().fg(dot_color)),
                Span::styled(format!("{:<12}", a.name), Style::default().fg(Color::White)),
                Span::styled(
                    format!(" {}", a.harness),
                    Style::default().fg(Color::DarkGray),
                ),
            ]))
        })
        .collect();

    let running = app.agents.iter().filter(|a| a.status() == "running").count();
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            format!(" fleet {}/{} ", running, app.agents.len()),
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        ));

    // ListState drives auto-scroll: the focused row stays visible no matter how
    // many agents there are. A fresh state each frame is fine — ratatui recomputes
    // the scroll offset to keep the selection in view.
    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED),
    );
    let mut state = ListState::default();
    state.select(Some(app.focused));
    f.render_stateful_widget(list, area, &mut state);
}

fn render_main(f: &mut Frame, app: &App, area: Rect) {
    let Some(a) = app.focused_agent() else {
        f.render_widget(
            Paragraph::new("no agents").block(Block::default().borders(Borders::ALL)),
            area,
        );
        return;
    };

    let title = format!(
        " {} · {} · {} ",
        a.name,
        a.harness,
        a.status()
    );
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        title,
        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    ));

    a.session.with_screen(|screen| {
        f.render_widget(PseudoTerminal::new(screen).block(block), area);
    });
}

fn render_status(f: &mut Frame, app: &App, area: Rect) {
    let key = |k: &str| Span::styled(format!(" {k} "), Style::default().fg(Color::Black).bg(Color::Cyan));
    let dim = |s: &str| Span::styled(s.to_string(), Style::default().fg(Color::DarkGray));

    let line = if app.zoomed {
        Line::from(vec![
            key("Ctrl+B"),
            dim(" overview  "),
            key("Ctrl+Q"),
            dim(" quit  "),
            dim("(keys → agent)"),
        ])
    } else {
        Line::from(vec![
            key("↑↓/Tab"),
            dim(" switch  "),
            key("Enter/z"),
            dim(" zoom  "),
            key("Ctrl+Q"),
            dim(" quit"),
        ])
    };
    f.render_widget(Paragraph::new(line), area);
}
