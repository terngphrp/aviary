# ADR-004: Accurate state via Claude lifecycle hooks (not headless stream-json)

**Status:** Accepted (2026-06-13, during v0.4) — refines ADR-001's control-channel decision.

## Context
ADR-001 chose a two-channel model and named the **control channel** as headless,
structured output (`claude --output-format stream-json` / `kimi acp` / `grok
--output-format json`), to be "100% trusted, no scrape." v0.0–v0.3 shipped PTY-only
with a 45s output-silence heuristic for state; v0.4 was meant to add the real channel.

Building it surfaced a hard constraint not obvious at ADR-001 time: **a single Claude
process is either an interactive PTY TUI or a headless stream-json emitter — not both.**
Going headless to get accurate state would discard the embedded interactive pane that is
the product's whole point (watch + drive agents live). Running *two* processes per agent
(one headless for control, one PTY for watch) doubles cost and risks divergence.

## Decision
Get accurate claude state from **lifecycle hooks reported onto the existing bus**, keeping
the single interactive PTY process:
- Launch each claude agent with injected `--settings` JSON (no file written, no trust
  prompt) defining hooks: `SessionStart`/`UserPromptSubmit` → `running`,
  `Notification`/`Stop` → `idle` (needs you). The hook shells out to `aviary ctl state`.
- `aviary ctl` resolves the control file via `git --git-common-dir`, so a hook firing in
  an agent's worktree appends to the **main** repo's bus.
- `App` state precedence: process exit (done/error) > hook-reported state > silence
  heuristic; a "running" claim gone silent past the stall threshold still degrades to idle.
- Finished/Error keep coming from process exit, not hooks.

## Consequences
- Keeps the interactive embed (ADR-001 display model) AND gets exact running↔idle
  transitions — the best of both, single process, reusing the bus we already built.
- **claude-only.** grok and kimi expose no equivalent hooks (verified: only headless
  `--output-format` / `kimi acp`), so they stay on the heuristic. Accurate state for them
  would require the headless mode rejected here — left as an opt-in future option.
- This **supersedes ADR-001's "control channel = headless stream-json"** for claude.
  ADR-001's two-channel *intent* (decide on a trusted signal, not screen-scraping) stands;
  the signal is hooks, not stream-json.
- `trait Harness` stays deferred (ADR-003): one structured channel can't be generalized
  honestly. Revisit when a second provider gains a structured channel.
