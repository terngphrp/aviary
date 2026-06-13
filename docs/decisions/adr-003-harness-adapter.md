# ADR-003: Harness adapter — plain match now, `trait Harness` deferred to v0.4

**Status:** Accepted (2026-06-13, during v0.1 walking skeleton)

## Context
Aviary drives multiple agent CLIs (claude / kimi / grok / shell) that differ in:
- **launch invocation** — claude/grok take the prompt as an arg + an auto-approve flag;
  kimi types the task into its input box and pauses on a permission prompt; shell is `-i`.
- **structured control** (future) — `claude --output-format stream-json`,
  `kimi acp` (ACP/JSON-RPC), `grok --output-format json`, `codex exec` — the channel
  Aviary will use to read accurate state (Running/WaitingInput/Finished/Error/Stuck)
  instead of scraping the PTY (ADR-001 two-channel model).

The clean-architecture instinct is to define `trait Harness { send_task / next_event /
get_state }` up front.

## Decision: defer the trait

v0.1 needs only the **launch invocation**, so it uses a plain match in
`src/harness.rs::build_command`. No trait yet.

The trait's real payload is `next_event` / `get_state` over the structured control
channel — and that is a v0.4 concern (per todo_v0). Defining the trait now, before we
have parsed a single stream-json event from each provider, would be **speculative
generality**: the interface would be guessed, not extracted from working adapters.
We will have three concrete control-channel parsers by v0.4; the trait extracted from
those will be honest.

## Consequences
- v0.1: adding a harness = one match arm in `build_command`. Cheap, obvious.
- The PTY watch channel (`PtySession`) is already harness-agnostic — it just moves bytes.
- v0.4: introduce `trait Harness`, implement per provider, and route the App's state
  off `get_state` instead of the heuristic stall detection from v0.2.
- Risk accepted: a little churn at v0.4 when the match becomes trait dispatch. Small,
  localized, and informed by real event shapes — a good trade vs guessing now.
