# Wedge — triage, stall detection, per-agent change log

**Date:** 2026-06-13
**Status:** Built + headlessly verified (unit tests + dry-run). Visual pass pending.

This is the defensible differentiator from the PRD: the calm "who needs me / what
did they change" supervision layer, on top of the fleet/grid model.

## What it adds
- **Agent state (heuristic)** — `Running` / `Idle` / `Finished` / `Error`, derived in
  `state.rs` from: child exit (clean→done, non-zero→error) and output silence
  (no output for ≥ `STALL` = 45s → idle). Precise WaitingInput vs Stuck waits for the
  v0.4 control channel (ADR-001); for now `Idle` is the "probably needs you" bucket.
- **Triage banner** — top of the sidebar: `⚠ N need you  <names>`, most urgent first
  (Error > Idle), so you see who to attend to in one glance.
- **Tiered, calm coloring** — Error `✗` red, Idle `●` yellow (these pop); Running `·`
  dim green, Finished `○` gray (these stay quiet). Running never shouts.
- **Per-agent change log** (`c`) — `git -C <worktree> status --short` + `diff --stat HEAD`
  shown in the preview pane: exactly what this agent touched, no manual `git`.

## Plumbing
| Module | Change |
|--------|--------|
| `pty` | `last_activity` (Instant, bumped in the reader thread) → `idle_for()`; `poll_exit()`/`exit_ok()` reap the child via `try_wait` |
| `state` | `AgentState` + `derive()` + `rank()`/`label()`/`needs_you()` + `STALL` const (unit-tested) |
| `changelog` | `summary(worktree)` — status + diff-stat |
| `app` | `poll_states()` each frame; `state()` per agent; `needs_you()` triage list; `toggle_changelog()` |
| `ui` | triage banner, state dots/colors, change-log panel; pane/sidebar use `state().label()` |
| `main` | `poll_states()` in loop; `c` toggles change log; `Esc` clears it first |

## Verified
- Unit tests: `state::derive` (idle/error/done/running), triage rank/needs_you, grid nav — 5 pass.
- dry-run: `date` agent resolves to `done`, `shell` stays `running` (exit tracking works).
- `git status --short` picks up worktree changes (change-log source).
- build + clippy(all-targets) clean; 0 orphans on exit.

## Run from anywhere
`cargo install --path .` puts `aviary`/`aviary-spike` on PATH. Config resolution:
`./aviary.toml` → else `~/.config/aviary/aviary.toml` → else a helpful error.

## Keys (updated)
Sidebar: `↑↓` focus · `Space` select · `a` fleet · `n` +group · `Enter` grid ·
`b` broadcast · `c` changes · `Esc` clear · `Ctrl+Q` quit.

## Deferred (honest)
- WaitingInput vs Stuck precision, accurate state → **v0.4** structured control channel.
- OS/desktop notifications — v0.2 keeps notification *visual* (banner + tiered color) only.
- Stall threshold is a fixed 45s const — make it per-agent/config later if needed.
- kill-tree, `aviary clean`, daemonless cwd-scan → **v0.3** process hygiene.
