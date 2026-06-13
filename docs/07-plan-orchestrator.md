# `aviary plan` — claude decomposes work into a pane-per-task fleet

**Date:** 2026-06-13
**Status:** Built + verified (parser unit tests + `--from`/`--dry-plan`). Live claude run pending.
**Scope note:** This is the orchestrator the PRD deferred to v1. Pulled forward on
user request. It is **on-demand** (you run `aviary plan "<work>"`), not a background
auto-orchestrator, so it stays within the "no daemon, user-in-control" spirit.

## What it does
```
aviary plan "<high-level work>" [--repo <path>] [--harness claude] [--from tasks.json] [--dry-plan]
```
1. Asks **claude** (headless: `claude -p "<decompose prompt>" --output-format json`,
   run inside `--repo`, default cwd) to split the work into **2–6 independent**
   parallel sub-tasks (different files/areas so agents don't collide).
2. Spawns **one agent per sub-task** — each in its own git worktree, `harness=claude`
   (override with `--harness`), with the sub-task as its prompt and `description`
   = what that pane is doing.
3. Opens straight into a **tile-per-task grid** (all selected). Navigate panes
   (`↑↓←→`/`1-9`), `Enter` to drive one, `Esc` back — see what each is doing.

So: one command → claude breaks the work down → N live panes, each labelled.

## Flags
- `--repo <path>` — repo to cut worktrees from (default: cwd; must be a git repo).
- `--harness <h>` — worker harness for the sub-tasks (default `claude`).
- `--from <tasks.json>` — skip the claude call, load tasks from a file (bare JSON
  array or claude's `{"result": "..."}` envelope). For testing / re-runs.
- `--dry-plan` — print the decomposition and exit (no spawning).

## Task shape (what claude returns / `--from` expects)
```json
[
  {"name": "button-migrate", "description": "migrate Button callsites",
   "task": "update every import of the old Button in src/components ..."},
  {"name": "auth-tests", "description": "unit tests for auth",
   "task": "write tests in tests/auth.rs covering ..."}
]
```
Names are slugified + de-duplicated into worktree/branch names.

## Robustness
- `planner::parse_tasks` handles the JSON envelope and ```json fences, errors
  clearly (echoes the raw output) if claude returns non-JSON — unit-tested.
- Empty task list → error (won't open an empty cockpit).
- `claude` non-zero exit → error with its stderr.

## Verified
- Unit tests: bare array, claude-envelope-with-fences, empty/invalid → error (3, in `planner.rs`).
- `--dry-plan --from`: parses both forms; slugify de-dupes collided names.
- build + clippy(all-targets) + 8 tests green.

## Try it
```sh
cd <a git repo>
aviary plan "add input validation across all API handlers"
# claude plans → panes open → 1-9 / arrows to look around, Enter to drive one
```
Test the wiring without spending claude tokens:
```sh
aviary plan --from tasks.json --dry-plan      # see the parsed tasks
aviary plan --from tasks.json --harness shell # spawn shells per task (no claude)
```

## Deferred / next
- Stream the planner (show "planning…" progress live) instead of a blocking call.
- Persist a generated plan to `aviary.toml` so it can be re-run/edited.
- Dependencies between tasks (DAG) — current model assumes independence.
- Accurate per-pane state/summary via the v0.4 control channel (still heuristic now).
