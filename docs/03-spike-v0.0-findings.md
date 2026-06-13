# Spike v0.0 — Findings (PTY-embed render feasibility)

**Date:** 2026-06-13
**Artifact:** `src/bin/spike.rs` (`aviary-spike` binary; promoted into the v0.1 app modules)
**Stack proven:** Rust 1.96 · ratatui 0.30.1 · tui-term 0.3.4 · portable-pty 0.9 · vt100 0.16.2 · crossterm 0.29

## What the spike does
- Spawns an agent (`claude` | `kimi` | `grok` | `shell`) in a PTY sized to the **inner** render area (border + status bar accounted — avoids the size-mismatch garbling the tui-term example has).
- Pipes PTY output → `vt100::Parser` → `tui_term::PseudoTerminal` widget in a ratatui pane.
- Forwards keys with full encoding (Esc / Ctrl+letter / Alt / arrows / Fn / Tab — no `todo!()` panics). `Ctrl+Q` quits aviary; everything else reaches the agent.
- Real PTY resize on terminal resize (`master.resize()` → SIGWINCH) **and** parser `set_size`.
- Kills the child PTY process on exit (process-hygiene preview).
- `--probe <agent> [secs]` headless mode: dumps what vt100 captured, no TTY needed.

## Closed automatically (evidence)
| Risk | Result | Evidence |
|------|--------|----------|
| **Crate version hell** (tui-term lags ratatui) | ✅ CLOSED | `cargo build` clean. tui-term 0.3.4 → ratatui-core 0.1 / ratatui-widgets 0.3 → resolves with ratatui 0.30.1. |
| **PTY + vt100 capture pipeline** | ✅ WORKS | `--probe date` captured `Sat Jun 13 ... 2026` exactly into the vt100 screen (30 bytes, 1 row, cursor advanced). |
| **Agent spawns into PTY** | ✅ CONFIRMED | `claude` + `grok` probe processes were live in the PTY (nested agent procs visible in `ps`). Binaries launch under the PTY slave. |

## Remaining = human visual go/no-go (run in a real terminal)
The probe proves *capture*, not *ratatui render fidelity*. That requires eyes on a real TTY.
Headless probing of the interactive agents is blocked by this nested session (harness backgrounds long-running TTY procs), so this step is manual by design — it matches the spike's defined go/no-go.

```sh
cd ~/Downloads/work/aviary
cargo run --bin aviary-spike -- claude     # then kimi, then grok
cargo run --bin aviary-spike -- shell      # control case (interactive zsh prompt)
# Ctrl+Q to quit aviary; all other keys go to the agent
```

### Checklist — run in Ghostty, then iTerm2, then Apple Terminal
- [ ] Agent splash/UI renders **not garbled** (alt-screen + true-color colours correct)
- [ ] Typing reaches the agent; Esc / arrows / Ctrl+C behave inside the agent
- [ ] Resize the window → agent reflows cleanly (no torn frame / stale rows)
- [ ] `Ctrl+Q` exits aviary and leaves **no orphan** agent process (`ps aux | grep -E 'claude|grok|kimi'`)

### Decision rule (from todo_v0 / ADR-001)
- Clean render in all three terminals → **GO**: proceed to v0.1 walking skeleton; this binary is the seed.
- Badly garbled (alt-screen/true-color torn, unfixable) → **NO-GO**: switch to attach-out/zoom model (ADR-001 fallback).

## Notes for v0.1
- `arch -arm64` prefix not needed when aviary itself runs arm64 (children inherit). Only matters if launched under an x86_64 tmux server (the Rosetta gotcha). Add as an opt-in wrapper, not default.
- Env is propagated explicitly + `TERM=xterm-256color` + `COLORTERM=truecolor` forced (agents probe both).
- Backspace → `0x7f`, Enter → `\r` (raw-mode correct; differs from the tui-term example which sent `\n`).
- PseudoTerminal is sized to the block's **inner** area, not the full terminal — keep this invariant in v0.1's multi-pane layout.
