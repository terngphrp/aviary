# v0.2 — Fleets, adaptive grid, multi-select broadcast

**Date:** 2026-06-13
**Status:** Built + headlessly verified (`--dry-run`). Visual pass pending.
**Note:** This milestone replaced the originally-planned wedge (triage/stall/change-log)
on user request. The wedge is re-queued for the next milestone.

## What changed
v0.1 was a single flat fleet with one focused preview. v0.2 adds organization for
working at scale:

- **Fleets** — agents are grouped into named fleets with a `description`. Config is
  `[[fleets]]` + nested `[[fleets.agents]]`; the legacy flat `[[agents]]` still works
  (folded into a "default" fleet).
- **Descriptions** — each agent and fleet carries a `description` shown in the sidebar
  (what this agent/fleet is for).
- **Multi-select** — `Space` ticks agents across fleets; `f` ticks/unticks a whole fleet.
- **Adaptive grid** — `g` tiles the selected agents live: 1=full, 2=L/R, 3=row of 3,
  4=2×2, >4=√-grid. With nothing selected it shows just the focused agent.
- **Broadcast** — `b` opens an input line; `Enter` sends the line (+CR) to every
  selected agent at once (the "command across fleets" action).

## Views & keys
**Sidebar** (default): fleet-grouped list (description, status dot, select mark ◼) +
preview of the focused agent.
- `↑↓` / `Tab` focus · `Space` select · `f` select-fleet · `g`/`Enter` grid
- `b` broadcast-to-selected · `Esc` clear selection · `Ctrl+Q` quit

**Grid**: one tile per shown agent; active pane has a cyan border.
- `Ctrl+O` cycle active pane · `Ctrl+B` back to sidebar · `Ctrl+Q` quit
- every other key → the active pane's agent (Tab included, so agent autocomplete works)

**Broadcast input**: type · `Enter` send to selected · `Esc` cancel.

## Architecture deltas
| Module | Change |
|--------|--------|
| `config` | `[[fleets]]` + `FleetConfig`; `AgentConfig.description`; legacy-flat fallback |
| `app` | `Fleet{name,desc,members}`; `selected: HashSet`; `View{Sidebar,Grid}`; `grid_set()`, `broadcast_line()`, fleet/selection ops |
| `ui` | grouped sidebar, `grid_rects(area,n)` (1/2/3/4/√), multi-pane render, broadcast line |
| `main` | view-aware key routing + per-pane PTY resize (`sync_sizes`) |

## Verified headlessly (`--dry-run`)
- 3 agents across 2 fleets launched, grouped output with descriptions.
- Each agent isolated in its own worktree; `date` agents captured end-to-end.
- 0 orphans after exit; `cargo build` + `cargo clippy --all-targets` clean.

## Still needs a human (real terminal)
- [ ] Grid renders cleanly at 2 / 3 / 4 panes (no garble, borders correct)
- [ ] Active-pane highlight + `Ctrl+O` cycling reads clearly
- [ ] Keys reach the active grid pane; `Ctrl+B` returns to sidebar
- [ ] Broadcast: select 2–3 shells, `b`, type `echo hi`, `Enter` → all run it
- [ ] No orphan processes on `Ctrl+Q`

## Watch-items / rough edges
- **Small panes for Ink TUIs**: claude/grok/kimi want ≥~80 cols; a 2×2 grid gives each
  ~half width and may wrap. Fine for shells; cramped for rich agent UIs. If it bites,
  cap grid size or add a "max N live panes" guard.
- Status is still binary (running/exited) — the triage/stall/change-log wedge is the
  next milestone and will layer on top of this fleet model.
- Grid pane cycling is `Ctrl+O` (not Tab) so the agent keeps Tab. Revisit if it clashes.
