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
    app::{AgentRuntime, App, BusEvent, View},
    check::CheckStatus,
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
                render_buslog(f, app, buslog);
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

/// Tiered: error and blocked are red (work has stopped), idle is yellow (your
/// turn), quiet is a dimmer yellow question (a guess); running is a calm green.
fn state_dot(s: AgentState) -> (&'static str, Color) {
    match s {
        AgentState::Error => ("✗", Color::Red),
        AgentState::Blocked => ("!", Color::LightRed),
        AgentState::Idle => ("●", Color::Yellow),
        AgentState::Quiet => ("?", Color::Yellow),
        AgentState::Running => ("·", Color::Green),
        AgentState::Finished => ("○", Color::DarkGray),
        AgentState::Sleeping => ("z", Color::DarkGray),
    }
}

/// One-character check result for a sidebar row. Only a bad result is
/// coloured; a pass is grey so it never competes with a real alarm.
fn check_mark(check: &CheckStatus) -> (&'static str, Color) {
    match check {
        CheckStatus::NotRun => (" ", Color::DarkGray),
        CheckStatus::Queued | CheckStatus::Running => ("…", Color::DarkGray),
        CheckStatus::Passed => ("✓", Color::DarkGray),
        CheckStatus::Failed(_) => ("F", Color::Red),
        CheckStatus::Unrunnable(_) => ("E", Color::Red),
    }
}

fn check_label(check: &CheckStatus) -> Option<&'static str> {
    match check {
        CheckStatus::NotRun => None,
        CheckStatus::Queued | CheckStatus::Running => Some("checking"),
        CheckStatus::Passed => Some("check ok"),
        CheckStatus::Failed(_) => Some("check FAILED"),
        CheckStatus::Unrunnable(_) => Some("check ERROR"),
    }
}

/// Compact cost for a narrow column. The `~` is deliberate: this is claude's
/// own API-price estimate, not a bill.
pub fn format_cost(usd: f64) -> String {
    if usd < 10.0 {
        format!("~${usd:.2}")
    } else {
        format!("~${usd:.0}")
    }
}

/// Right-hand cell of a sidebar row: check mark, then cost if known.
fn row_tail(a: &AgentRuntime) -> (String, Color) {
    let (mark, color) = check_mark(&a.check);
    let cost = a.cost_usd().map(format_cost).unwrap_or_default();
    (format!("{mark} {cost}").trim_end().to_string(), color)
}

/// A banner line: a coloured count chip, then as many names as fit.
fn banner_line(chip: String, chip_style: Style, names: Vec<&str>, width: usize, text: Color) -> Line<'static> {
    let room = width.saturating_sub(chip.chars().count() + 1);
    Line::from(vec![
        Span::styled(chip, chip_style),
        Span::styled(format!(" {}", truncate(&names.join(" "), room)), Style::default().fg(text)),
    ])
}

fn render_sidebar(f: &mut Frame, app: &App, area: Rect) {
    let mut items: Vec<ListItem> = Vec::new();
    let mut focused_row = 0usize;

    let width = area.width.saturating_sub(2) as usize;
    let names = |idxs: &[usize]| -> Vec<&str> { idxs.iter().map(|&i| app.agents[i].name.as_str()).collect() };

    // Triage, two tiers. Red: something is broken until you act. Below it, a
    // quiet line for agents that are simply free — so a fleet that all ends its
    // turn at once doesn't bury the one that's stuck.
    let needs = app.needs_you();
    let ready = app.ready();
    if !needs.is_empty() {
        items.push(ListItem::new(banner_line(
            format!(" ⚠ {} need you ", needs.len()),
            Style::default().fg(Color::Black).bg(Color::LightRed).add_modifier(Modifier::BOLD),
            names(&needs),
            width,
            Color::LightRed,
        )));
    }
    if !ready.is_empty() {
        items.push(ListItem::new(banner_line(
            format!(" {} ready ", ready.len()),
            Style::default().fg(Color::Black).bg(Color::Yellow),
            names(&ready),
            width,
            Color::DarkGray,
        )));
    }
    if !needs.is_empty() || !ready.is_empty() {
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
            // Blank when unselected: a grey dot here looked like the green
            // "running" dot right next to it.
            let check = if app.selected.contains(&idx) { "◼" } else { " " };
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
            // name, then a description clipped to leave the right-hand cell
            // (check + cost) aligned at the edge.
            let (tail, tail_color) = row_tail(a);
            let used = 6 + a.name.chars().count(); // "  ◼ ● " + name
            let tail_width = tail.chars().count();
            let room = width.saturating_sub(used + tail_width + 3);
            let detail = truncate(a.description.as_deref().unwrap_or(&a.harness), room);
            let gap = width.saturating_sub(used + 2 + detail.chars().count() + tail_width);
            spans.push(Span::styled(format!("  {detail}"), Style::default().fg(Color::DarkGray)));
            spans.push(Span::raw(" ".repeat(gap)));
            // One attention colour per row: a red check mark only when the
            // state glyph isn't already carrying the alarm.
            let tail_color = if a.state().is_alarm() { Color::DarkGray } else { tail_color };
            spans.push(Span::styled(tail, Style::default().fg(tail_color)));
            items.push(ListItem::new(Line::from(spans)));
        }
    }

    let total = app.total_cost_usd().map(|usd| format!(" · {}", format_cost(usd))).unwrap_or_default();
    let title = format!(" fleets · {} selected{total} ", app.selected_count());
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
fn render_buslog(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default().borders(Borders::ALL).title(Span::styled(
        " bus ",
        Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    ));
    let rows = (area.height.saturating_sub(2) as usize).max(1);
    let width = area.width.saturating_sub(2) as usize;
    // Read from the in-memory tail — no filesystem access on the render path.
    let events: Vec<&BusEvent> = app.bus.iter().rev().take(rows).rev().collect();

    if events.is_empty() {
        f.render_widget(
            Paragraph::new("no bus traffic yet")
                .block(block)
                .style(Style::default().fg(Color::DarkGray)),
            area,
        );
        return;
    }

    let items: Vec<ListItem> = events.iter().map(|&e| buslog_item(e, width)).collect();
    f.render_widget(List::new(items).block(block), area);
}

/// One bus line: a color-tagged verb chip + a truncated detail (newest at bottom).
/// Anything that didn't go through gets a red FAIL chip and the reason.
fn buslog_item(event: &BusEvent, width: usize) -> ListItem<'static> {
    let (verb, color, detail): (&str, Color, String) = match event {
        BusEvent::Applied(cmd) => command_chip(cmd),
        BusEvent::Failed(_, why) => ("FAIL", Color::Red, why.clone()),
        BusEvent::Invalid(line) => ("FAIL", Color::Red, format!("not a command: {line}")),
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

fn command_chip(cmd: &Command) -> (&'static str, Color, String) {
    match cmd {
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
        Command::Session { name, .. } => ("sess", Color::Gray, name.clone()),
        Command::Cost { name, usd, .. } => ("cost", Color::Gray, format!("{name} {}", format_cost(*usd))),
    }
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
    let mut title = format!(" {drive}{mark}{} · {} · {}", a.name, a.harness, a.state().label());
    if let Some(label) = check_label(&a.check) {
        title.push_str(&format!(" · {label}"));
    }
    // A scrolled-back pane shows the past: new output and anything typed are
    // out of sight, so say so.
    let back = a.session.scrolled_back();
    if back > 0 {
        title.push_str(&format!(" · ↑{back} NOT LIVE"));
    }
    title.push(' ');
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

    // An unacknowledged failure owns the line, in every view, until dismissed.
    if let Some(msg) = app.alert.as_deref() {
        let width = area.width as usize;
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" ✗ ", Style::default().fg(Color::Black).bg(Color::Red)),
                Span::styled(
                    format!(" {}", truncate(msg, width.saturating_sub(18))),
                    Style::default().fg(Color::LightRed),
                ),
                dim("  "),
                key("Esc"),
                dim(" dismiss"),
            ])),
            area,
        );
        return;
    }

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
                key("z"),
                dim(" sleep  "),
                key("v"),
                dim(" check  "),
                key("PgUp"),
                dim(" scroll  "),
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
                // The grid has no sidebar, so the triage count rides here.
                grid_triage(app),
                key("↑↓←→/1-9"),
                dim(" pane  "),
                key("PgUp"),
                dim(" scroll  "),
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

/// Triage count for views without a sidebar; empty when nothing needs you.
fn grid_triage(app: &App) -> Span<'static> {
    match app.needs_you().len() {
        0 => Span::raw(""),
        n => Span::styled(
            format!(" ⚠ {n} need you "),
            Style::default().fg(Color::Black).bg(Color::LightRed).add_modifier(Modifier::BOLD),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testkit::*;
    use ratatui::{backend::TestBackend, Terminal};

    /// Draw the cockpit into an off-screen terminal and return it as text rows.
    fn screen(app: &App) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(110, 24)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..buffer.area.height)
            .map(|y| (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    fn sidebar(rows: &[String]) -> Vec<String> {
        rows.iter().map(|r| r.chars().take(LIST_WIDTH as usize).collect()).collect()
    }

    fn has(rows: &[String], needle: &str) -> bool {
        rows.iter().any(|r| r.contains(needle))
    }

    #[test]
    fn an_empty_cockpit_draws_without_a_banner() {
        let base = project("ui-empty");
        let app = cockpit(&base, vec![]);

        let rows = screen(&app);

        assert!(has(&rows, "fleets · 0 selected"));
        assert!(has(&rows, "no agents"));
        assert!(!has(&rows, "need you") && !has(&rows, "ready"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_blocked_agent_is_in_the_red_tier_and_an_idle_one_only_in_ready() {
        let base = project("ui-tiers");
        let mut app = cockpit(&base, vec![shell_agent("stuck", &base, None), shell_agent("free", &base, None)]);
        report(&mut app, "stuck", "blocked");
        report(&mut app, "free", "idle");

        let rows = sidebar(&screen(&app));

        let needs = rows.iter().find(|r| r.contains("need you")).expect("red banner");
        let ready = rows.iter().find(|r| r.contains("ready")).expect("ready line");
        assert!(needs.contains("1 need you") && needs.contains("stuck") && !needs.contains("free"), "{needs}");
        assert!(ready.contains("1 ready") && ready.contains("free"), "{ready}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_row_shows_its_check_mark_and_cost_at_the_right_edge() {
        let base = project("ui-row");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, Some("exit 1"))]);
        report(&mut app, "a", "idle");
        tick_until(&mut app, "check to finish", |app| !app.agents[0].check.is_pending());
        app.apply(Command::Cost { name: "a".into(), session_id: "s".into(), usd: 3.5 });

        let rows = sidebar(&screen(&app));

        let row = rows.iter().find(|r| r.contains("● a")).expect("agent row");
        assert!(row.trim_end_matches(['│', ' ']).ends_with("F ~$3.50"), "{row:?}");
        assert!(has(&rows, "~$3.50 "), "fleet total belongs in the title");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_alert_owns_the_status_line_in_the_grid_too() {
        let base = project("ui-alert");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);
        app.alert = Some("a: check failed".into());
        app.enter_grid();

        let rows = screen(&app);

        let last = rows.last().unwrap();
        assert!(last.contains("a: check failed") && last.contains("dismiss"), "{last}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_grid_carries_the_triage_count_it_has_no_sidebar_for() {
        let base = project("ui-grid");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);
        report(&mut app, "a", "blocked");
        app.enter_grid();

        let rows = screen(&app);

        assert!(rows.last().unwrap().contains("1 need you"), "{}", rows.last().unwrap());
        assert!(has(&rows, "a · shell · blocked"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_sleeping_agent_is_marked_in_the_row_and_the_pane_title() {
        let base = project("ui-sleep");
        let mut app = cockpit(&base, vec![shell_agent("a", &base, None)]);
        report(&mut app, "a", "idle");
        app.toggle_sleep();
        app.poll_states();

        assert!(has(&sidebar(&screen(&app)), "z a"));
        assert!(has(&screen(&app), "a · shell · asleep"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cost_is_compact_and_marked_approximate() {
        assert_eq!(format_cost(0.0), "~$0.00");
        assert_eq!(format_cost(3.456), "~$3.46");
        assert_eq!(format_cost(42.7), "~$43");
    }

    #[test]
    fn long_text_is_clipped_to_one_row() {
        assert_eq!(truncate("a  b\n c", 10), "a b c");
        assert_eq!(truncate("abcdefgh", 5), "abcd…");
        assert_eq!(truncate("anything", 0), "");
    }

    #[test]
    fn grid_tiles_the_requested_number_of_panes() {
        let area = Rect::new(0, 0, 100, 40);

        for n in [1, 2, 3, 4, 5, 9] {
            assert_eq!(grid_rects(area, n).len(), n, "{n} panes");
        }
    }
}
