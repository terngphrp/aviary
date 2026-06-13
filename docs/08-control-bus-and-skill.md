# Control bus (`aviary ctl`) + the `aviary-dev` skill

**Date:** 2026-06-13
**Status:** Built + verified (unit tests + ctl JSON round-trip). Live-apply in the TUI pending visual test.
**Scope note:** This is the inbound control channel / fleet bus (PRD deferred it to v1),
pulled forward on request. It is **on-demand + file-based** (no daemon, no socket) — fits
the daemonless wedge.

## How an agent (or you) commands a running aviary
A running cockpit tails `./.aviary/control.jsonl` and applies each appended JSON line
**live**. `aviary ctl` is the writer:

```sh
aviary ctl spawn  --name helper --harness claude --task "..." --desc "..." [--fleet F] [--repo R]
aviary ctl send   --to alpha --text "git status"          # types a line (+CR) into alpha
aviary ctl broadcast (--to a,b | --all) --text "rebase"    # to many at once
aviary ctl note   --name alpha --desc "refactoring auth"   # update the pane label
aviary ctl state  --name alpha --state running|idle|done|error   # self-report -> triage
aviary ctl kill   --name beta                              # stop + drop the pane
```

This makes aviary a **router**: any worker that can run shell (claude/grok/codex) can
`aviary ctl send --to <other>` to message a teammate, or `note`/`state` to report back —
the seed of the full fleet bus. "Agents talking to each other" = agents using `ctl`.

## Mechanism
- `control.rs`: `Command` enum (serde, `tag="cmd"`), `append()` (ctl writer),
  `ControlTail` (the cockpit's reader — reads only newly-appended complete lines, best-effort).
- `app.rs::apply()`: spawn (live worktree+PTY, into a named/auto fleet), send/broadcast,
  note (description), state (`manual_state` overrides the heuristic), kill (mark dead,
  drop from UI, keep index stable).
- `main.rs`: `aviary ctl …` subcommand builds the JSON; the run loop polls the tail each tick.

## Verified
- 10 unit tests (control command parse/round-trip + spawn defaults; plus planner/state/grid).
- `aviary ctl …` writes correct JSON lines for all six commands.
- build + clippy(all-targets) clean.
- Live application inside the TUI needs a visual test (spawn/kill/send while watching).

## The `aviary-dev` skill
A Claude Code skill at `~/.claude/skills/aviary-dev/SKILL.md` (user-global, not in this repo).
It encodes the loop: **you (Claude Code) = orchestrator**, aviary = cockpit, `ctl` = bus.
- decompose task → `aviary plan --from tasks.json` in a tmux window (human watches) →
  coordinate via `aviary ctl` → verify from worktrees → merge `aviary/<name>` branches one by one.
- Invoke with "aviary dev" / "/aviary-dev".

## Deferred
- Autonomous agent-to-agent coordination beyond routing (negotiation, help-requests) —
  depends on worker prompting (the skill), iterative.
- Persist a session's fleet/plan to `aviary.toml`.
- A visible event log of bus traffic in the UI.
- v0.3 process hygiene (kill-tree, `aviary clean`, daemonless cwd-scan) — still pending,
  now more relevant since `ctl spawn` can add agents.
