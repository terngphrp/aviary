# ADR-002: Worktree model — direct `git worktree` now, warm pool deferred

**Status:** Accepted (2026-06-13, during v0.1 walking skeleton)

## Context
Each agent must run in an isolated checkout so parallel agents don't trample one
another's working tree or branch. Two models were on the table:
- **A. Direct `git worktree add` per agent** — one worktree per agent, cut on demand.
- **B. Warm pool** (treehouse-style) — pre-created worktrees reused with deps + build
  cache intact, detached HEAD, auto in-use detection, auto cleanup.

## Decision: A for v0, B deferred to v1

v0.1 uses `git worktree add -B aviary/<name> .aviary/worktrees/<name>` directly
(`src/worktree.rs::ensure`, idempotent — reuses an existing worktree dir).

The warm pool (B) is real value but it is an **optimization for cold-start latency
and disk churn**, not a correctness requirement. For personal-use scale (3 agents,
launched occasionally) the cold start is acceptable. Pulling in treehouse now would
add an external dependency and a daemon-ish lifecycle that contradicts the
daemonless wedge. YAGNI until the cold start actually hurts.

## Consequences
- Worktrees live under `./.aviary/worktrees/<name>` (gitignored), branch `aviary/<name>`.
- Re-runs are safe: existing worktree dirs are reused, `-B` resets the branch to HEAD.
- v0.1 does **not** remove worktrees on exit — only kills the agent processes.
  Worktree/branch cleanup is `aviary clean` in v0.3 (the process-hygiene milestone).
- When/if we adopt the pool: `worktree::ensure/remove` is the seam to swap. The rest
  of the app only sees a `PathBuf`, so the blast radius is one module.
- Build cache is **not** shared across worktrees yet — each agent's repo builds cold.
  Acceptable now; a `post_create` warm-up hook is the v1 mitigation.
