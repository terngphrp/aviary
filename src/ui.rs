//! ratatui rendering: grouped sidebar (fleets), adaptive grid of live panes,
//! multi-select indicators, and the broadcast input line.

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph},
    Frame,
};
use tui_term::widget::PseudoTerminal;

use crate::{
    app::{App, View},
    control::Command,
    state::AgentState,
};

const LIST_WIDTH: u16 = 32;

/// Content size inside a bordered rect.
pub fn inner(rect: Rect) -> (u16, u16) {
    (
        rect.width.saturating_sub(2).max(1),
        rect.height.saturating_sub(2).max(1),
    )
}

/// (body, optional broadcast-input row, status row).
pub fn chrome(area: Rect, broadcasting: bool) -> (Rect, Option<Rect>, Rect) {
    if broadcasting {
        let r = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(area);
        (r[0], Some(r[1]), r[2])
    } else {
        let r = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
        (r[0], None, r[1])
    }
}

/// Body split for the sidebar view: (list, preview).
pub fn sidebar_split(body: Rect) -> (Rect, Rect) {
    let r = Layout::horizontal([Constraint::Length(LIST_WIDTH), Constraint::Min(0)]).split(body);
    (r[0], r[1])
}

/// Carve a compact bus event-log off the bottom of the sidebar list, but only
/// when the column is tall enough that the list still has room to breathe.
fn buslog_split(list: Rect) -> (Rect, Option<Rect>) {
    const BUS_H: u16 = 7; // border + ~5 events
    if list.height <= BUS_H + 4 {
        return (list, None);
    }
    let r = Layout::vertical([Constraint::Min(4), Constraint::Length(BUS_H)]).split(list);
    (r[0], Some(r[1]))
}

/// Tile `area` into `n` panes: 1=full, 2=L/R, 3=row, 4=2x2, then sqrt grid.
pub fn grid_rects(area: Rect, n: usize) -> Vec<Rect> {
    if n <= 1 {
        return vec![area];
    }
    let (rows, cols) = crate::grid::dims(n);
    let row_rects = Layout::vertical(vec![Constraint::Fill(1); rows]).split(area);
    let mut out = Vec::with_capacity(n);
    'outer: for &row in row_rects.iter() {
        let col_rects = Layout::horizontal(vec![Constraint::Fill(1); cols]).split(row);
        for &cell in col_rects.iter() {
            if out.len() >= n {
                break 'outer;
            }
            out.push(cell);
        }
    }
    out
}

pub fn render(f: &mut Frame, app: &App) {
    let (body, input, status) = chrome(f.area(), app.input_active());

    match app.view {
        View::Sidebar => {
            let (list, preview) = sidebar_split(body);
            let (list, buslog) = buslog_split(list);
            render_sidebar(f, app, list);
            if let Some(buslog) = buslog {
                render_buslog(f, buslog);
            }
            render_preview(f, app, preview);
        }
        View::Grid => render_grid(f, app, body),
    }

    if let Some(rect) = input {
        if let Some(buf) = app.naming.as_ref() {
            render_naming_input(f, rect, buf);
        } else if let Some(buf) = app.broadcast.as_ref() {
            render_broadcast_input(f, app, rect, buf);
        }
    }
    render_status(f, app, status);
}

/// Tiered: error/idle "pop" (red/yellow); running is a calm dim green; done muted.
fn state_dot(s: AgentState) -> (&'static str, Color) {
    match s {
        AgentState::Error => ("✗", Color::Red),
        AgentState::Idle => ("●", Color::Yellow),
        AgentState::Running => ("·", Color::Green),
        AgentState::Finished => ("○", Color::DarkGray),
    }
}

fn render_sidebar(f: &mut Frame, app: &App, area: Rect) {
    let mut items: Vec<ListItem> = Vec::new();
    let mut focused_row = 0usize;

    // Triage banner: who needs you, most urgent first.
    let needs = app.needs_you();
    if !needs.is_empty() {
        let names: Vec<String> = needs.iter().take(4).map(|&i| app.agents[i].name.clone()).collect();
        let more = if needs.len() > 4 {
            format!(" +{}", needs.len() - 4)
        } else {
            String::new()
        };
        items.push(ListItem::new(Line::from(vec![
            Span::styled(
                format!(" ⚠ {} need you ", needs.len()),
                Style::default().fg(Color::Black).bg(Color::Yellow).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!(" {}{more}", names.join(" ")),
                Style::default().fg(Color::Yellow),
            ),
        ])));
        items.push(ListItem::new(Line::from("")));
    }

    // A lone auto-generated "default" fleet (legacy flat config) gets no header.
    let hide_headers = app.fleets.len() == 1 && app.fleets[0].name == "default";

    for fleet in &app.fleets {
        if !hide_headers {
            let mut header = vec![Span::styled(
                format!("▸ {}", fleet.name),
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            )];
            if let Some(d) = &fleet.description {
                header.push(Span::styled(
                    format!("  {d}"),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            items.push(ListItem::new(Line::from(header)));
        }

        for &idx in &fleet.members {
            if idx == app.focused {
                focused_row = items.len();
            }
            let a = &app.agents[idx];
            let (dot, dot_color) = state_dot(a.state());
            let check = if app.selected.contains(&idx) { "◼" } else { "·" };
            let mut spans = vec![
                Span::styled(
                    format!("  {check} "),
                    Style::default().fg(if app.selected.contains(&idx) {
                        Color::Cyan
                    } else {
                        Color::DarkGray
                    }),
                ),
                Span::styled(dot.to_string(), Style::default().fg(dot_color)),
                Span::styled(
                    format!(" {}", a.name),
                    Style::default().fg(Color::White),
                ),
            ];
            if let Some(d) = &a.description {
                spans.push(Span::styled(
                    format!("  {d}"),
                    Style::default().fg(Color::DarkGray),
                ));
            } else {
                spans.push(Span::styled(
                    format!("  {}", a.harness),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            items.push(ListItem::new(Line::from(spans)));
        }
    }

    let title = format!(" fleets · {} selected ", app.selected_count());
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        title,
        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    ));
    let list = List::new(items).block(block).highlight_style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED),
    );
    let mut state = ListState::default();
    state.select(Some(focused_row));
    f.render_stateful_widget(list, area, &mut state);
}

/// A calm, glanceable tail of recent bus traffic (spawn/send/cast/note/state/kill).
fn render_buslog(f: &mut Frame, area: Rect) {
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        " bus ",
        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    ));
    // The cockpit runs from the project root (base), same as `ControlTail`.
    let base = std::env::current_dir().unwrap_or_default();
    let rows = (area.height.saturating_sub(2) as usize).max(1);
    let width = area.width.saturating_sub(2) as usize;
    let events = crate::control::read_recent(&base, rows);

    if events.is_empty() {
        f.render_widget(
            Paragraph::new("no bus traffic yet")
                .block(block)
                .style(Style::default().fg(Color::DarkGray)),
            area,
        );
        return;
    }

    let items: Vec<ListItem> = events.iter().map(|c| buslog_item(c, width)).collect();
    f.render_widget(List::new(items).block(block), area);
}

/// One bus line: a color-tagged verb chip + a truncated detail (newest at bottom).
fn buslog_item(cmd: &Command, width: usize) -> ListItem<'static> {
    let (verb, color, detail): (&str, Color, String) = match cmd {
        Command::Spawn { name, .. } => ("spawn", Color::Green, name.clone()),
        Command::Send { to, text } => ("send", Color::Cyan, format!("{to}: {text}")),
        Command::Broadcast { to, all, text } => {
            let tgt = if *all { "all".to_string() } else { to.join(",") };
            ("cast", Color::Yellow, format!("{tgt}: {text}"))
        }
        Command::Note { name, description } => {
            ("note", Color::Gray, format!("{name}: {description}"))
        }
        Command::State { name, state } => (
            "state",
            AgentState::from_label(state)
                .map(|s| state_dot(s).1)
                .unwrap_or(Color::Gray),
            format!("{name} → {state}"),
        ),
        Command::Kill { name } => ("kill", Color::Red, name.clone()),
    };

    let chip = format!(" {verb} ");
    let avail = width.saturating_sub(chip.len() + 1);
    ListItem::new(Line::from(vec![
        Span::styled(chip, Style::default().fg(Color::Black).bg(color)),
        Span::styled(
            format!(" {}", truncate(&detail, avail)),
            Style::default().fg(Color::DarkGray),
        ),
    ]))
}

/// Flatten whitespace and clip to `max` chars so a multi-line command stays on
/// one calm row.
fn truncate(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if max == 0 {
        return String::new();
    }
    if flat.chars().count() <= max {
        flat
    } else {
        let kept: String = flat.chars().take(max.saturating_sub(1)).collect();
        format!("{kept}…")
    }
}

fn pane_block(app: &App, idx: usize, active: bool, driving: bool) -> Block<'static> {
    let a = &app.agents[idx];
    let mark = if app.selected.contains(&idx) { "◼ " } else { "" };
    let drive = if active && driving { "▶ " } else { "" };
    let title = format!(" {drive}{mark}{} · {} · {} ", a.name, a.harness, a.state().label());
    let border = match (active, driving) {
        (true, true) => Color::Green,
        (true, false) => Color::Cyan,
        _ => Color::DarkGray,
    };
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .title(Span::styled(
            title,
            Style::default()
                .fg(if active { border } else { Color::Gray })
                .add_modifier(Modifier::BOLD),
        ))
}

fn render_preview(f: &mut Frame, app: &App, area: Rect) {
    // Change-log panel takes over the preview when active.
    if let Some((idx, text)) = &app.changelog {
        let name = app.agents.get(*idx).map(|a| a.name.as_str()).unwrap_or("?");
        let block = Block::default().borders(Borders::ALL).title(Span::styled(
            format!(" changes · {name} "),
            Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        ));
        f.render_widget(
            Paragraph::new(text.clone())
                .block(block)
                .style(Style::default().fg(Color::Gray)),
            area,
        );
        return;
    }

    if let Some(&idx) = app.grid_set().first() {
        let block = pane_block(app, idx, true, false);
        app.agents[idx]
            .session
            .with_screen(|s| f.render_widget(PseudoTerminal::new(s).block(block), area));
    } else {
        f.render_widget(
            Paragraph::new("no agents").block(Block::default().borders(Borders::ALL)),
            area,
        );
    }
}

fn render_grid(f: &mut Frame, app: &App, body: Rect) {
    let set = app.grid_set();
    let rects = grid_rects(body, set.len());
    let active = app.grid_focus.min(set.len().saturating_sub(1));
    for (pane, (&rect, &idx)) in rects.iter().zip(&set).enumerate() {
        let block = pane_block(app, idx, pane == active, app.grid_drive);
        app.agents[idx]
            .session
            .with_screen(|s| f.render_widget(PseudoTerminal::new(s).block(block), rect));
    }
}

fn render_naming_input(f: &mut Frame, area: Rect, buf: &str) {
    let line = Line::from(vec![
        Span::styled(
            " new group ",
            Style::default().fg(Color::Black).bg(Color::Green),
        ),
        Span::raw(" "),
        Span::styled(buf.to_string(), Style::default().fg(Color::White)),
        Span::styled("▏", Style::default().fg(Color::Cyan)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn render_broadcast_input(f: &mut Frame, app: &App, area: Rect, buf: &str) {
    let n = app.grid_set().len();
    let line = Line::from(vec![
        Span::styled(
            format!(" broadcast → {n} "),
            Style::default().fg(Color::Black).bg(Color::Yellow),
        ),
        Span::raw(" "),
        Span::styled(buf.to_string(), Style::default().fg(Color::White)),
        Span::styled("▏", Style::default().fg(Color::Cyan)),
    ]);
    f.render_widget(Paragraph::new(line), area);
}

fn render_status(f: &mut Frame, app: &App, area: Rect) {
    let key = |k: &str| Span::styled(format!(" {k} "), Style::default().fg(Color::Black).bg(Color::Cyan));
    let dim = |s: &str| Span::styled(s.to_string(), Style::default().fg(Color::DarkGray));

    // A transient toast (e.g. "saved layout") takes over the line when present.
    if let Some(msg) = app.status.as_deref() {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {msg}"),
                Style::default().fg(Color::Green),
            ))),
            area,
        );
        return;
    }

    let line = if app.naming.is_some() {
        Line::from(vec![key("Enter"), dim(" create group  "), key("Esc"), dim(" cancel")])
    } else if app.broadcast.is_some() {
        Line::from(vec![
            key("Enter"),
            dim(" send to selected  "),
            key("Esc"),
            dim(" cancel"),
        ])
    } else {
        match app.view {
            View::Sidebar => Line::from(vec![
                key("↑↓"),
                dim(" focus  "),
                key("Space"),
                dim(" select  "),
                key("a"),
                dim(" fleet  "),
                key("n"),
                dim(" +group  "),
                key("w"),
                dim(" save  "),
                key("Enter"),
                dim(" grid  "),
                key("b"),
                dim(" cast  "),
                key("c"),
                dim(" changes  "),
                key("Ctrl+Q"),
                dim(" quit"),
            ]),
            View::Grid if app.grid_drive => Line::from(vec![
                key("Esc"),
                dim(" stop driving  "),
                dim("(keys → agent)  "),
                key("Ctrl+Q"),
                dim(" quit"),
            ]),
            View::Grid => Line::from(vec![
                key("↑↓←→/1-9"),
                dim(" pane  "),
                key("Enter"),
                dim(" drive  "),
                key("b"),
                dim(" broadcast  "),
                key("Esc"),
                dim(" back  "),
                key("Ctrl+Q"),
                dim(" quit"),
            ]),
        }
    };
    f.render_widget(Paragraph::new(line), area);
}
