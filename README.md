# Aviary

A personal-use Rust TUI that supervises a fleet of AI coding agents
(claude / kimi / grok / shell), each in its own isolated git worktree — an
ADHD-friendly "calm cockpit" that shows you who needs you, what each agent
changed, and cleans up after itself.

<p align="center">
  <img src="logos/11.jpg" alt="Aviary — a fleet of coding-bird agents, each in its own pane and git worktree, supervised in one grid" width="440">
</p>

**The picture is the whole idea.** Each cell in the grid is one agent (`AGENT-03`,
`AGENT-12`, …) coding away in its **own pane** — and that pane is its **own git
worktree** (`git worktree add`, left edge). You watch them all at once instead of
`cd`-ing between terminals. The frame is the loop aviary runs *for* you: `git status
--porcelain` to see **what each one changed**, `cargo check && echo 'stable'` to know
it's safe, all wrapped in `fn supervise_fleet() -> Result<(), AgentError>`. When one
finishes (the `refactor complete` bird), it surfaces to you — *who needs me / what did
they do / clean up*, in one glance. It's git-native: every agent lives on its own branch.

> Status: v0.0–v0.4 shipped. PTY-embed render, fleets + adaptive grid + multi-select
> broadcast, the triage/stall/change-log wedge, `aviary plan` (now with a clarify-first
> interview), the `aviary ctl` control bus, process-group hygiene + `aviary clean`, and
> accurate claude state via lifecycle hooks. Visual TTY pass is the remaining gate.

---

## The pain it fixes

Running several coding agents in parallel (in tmux, or several terminals) breaks down fast:

1. **You don't know which agent needs you.** They sit waiting / stuck / finished while you
   scan terminals one by one.
2. **You don't know what each one changed.** You `cd` into worktrees and run `git` by hand.
3. **Orphans pile up.** Killed panes leave child processes and stale worktrees around.

Aviary is the cockpit that answers "who needs me / what did they do / clean up" in one glance.

It deliberately does **not** try to be another generic "parallel worktree agents" tool
(that space is crowded). The defensible wedge is the *integration* of three things no
terminal-native tool combines: **daemonless process hygiene**, **ADHD-first calm
supervision** (triage / stall / tiered alerts), and **deep per-agent audit** (change log).

---

## Features

- **Fleets** — group agents into named fleets, each with a description. `[[fleets]]` in
  `aviary.toml` (legacy flat `[[agents]]` still works).
- **Embedded panes** — every agent runs full-screen in a PTY rendered inside the TUI
  (`tui-term` + `portable-pty` + `vt100`). Watch and drive them live.
- **Adaptive grid** — tile the agents you select: 1 = full, 2 = split, 3 = row, 4 = 2×2,
  more = √-grid. Spatial pane navigation (arrows move geometrically).
- **Multi-select + broadcast** — tick agents across fleets, send one command to all of them.
- **Triage (the wedge)** — two tiers. A red `⚠ N need you` banner counts only what stays
  broken until you act: `error`, `blocked` (stuck on a prompt only you can answer) and a
  failed or unrunnable check. A calm `N ready` line lists agents that are simply free:
  `idle` (turn ended, your move) and `quiet` (silent, reason unknown). Failures stay on the
  status line, in every view, until you dismiss them with `Esc`.
- **Check gate** — set `check = "cargo check"` (top level of `aviary.toml`, or per agent)
  and the cockpit runs it in the agent's worktree each time a turn ends: `✓` exited 0,
  `F` failed, `E` could not run (missing command, 120s timeout). At most 2 run at once;
  going back to work discards the old result. `c` shows the command and its output. A
  pass means the command exited 0 — the agent owns the files it reads, so it is evidence,
  not proof. The command comes only from your config, never from the bus. Agents without
  hooks (grok/kimi) are checked on demand with `v`.
- **Sleep / wake** — `z` stops a finished-turn agent's process but keeps its row, worktree
  and conversation; `z` again restarts it with `claude --resume`. The conversation id is
  checkpointed to `.aviary/sleep/<name>.json` as soon as the agent reports it, so
  relaunching the cockpit over an existing worktree also continues the conversation
  instead of replaying the task. `aviary clean` leaves sleeping agents alone.
- **Scrollback** — each pane keeps 2000 rows; `PgUp`/`PgDn` scroll, the pane title shows
  `NOT LIVE` while scrolled, and typing snaps back. Full-screen programs keep no history.
- **Cost per agent (claude)** — shown as `~$` in each row and totalled in the sidebar
  title. It is claude's own running estimate at API prices, forwarded from its status
  line (your own status line command still runs). On a subscription it is not a bill.
  Blank means nothing was reported, not zero.
- **Accurate state for claude** — each claude agent self-reports via injected lifecycle
  hooks (permission/question dialog → blocked, `Stop` → idle, `SessionStart`/`UserPromptSubmit` → running)
  onto the bus, so triage is exact, not a 45s-silence guess. grok/kimi fall back to the
  silence heuristic (they expose no hooks). Process exit always yields done/error.
- **Per-agent change log** — commits since the base branch, uncommitted files and a
  `diff --stat` for each worktree, no manual `git`. Committed work stays visible.
- **Worktree write guard (claude)** — a `PreToolUse` hook (`aviary guard`) blocks
  Write/Edit/NotebookEdit outside the agent's worktree (temp dirs and claude's own
  `projects`/`plans`/`todos` folders excepted; the main checkout and sibling worktrees are
  always off limits). It is a fence against wandering, not a sandbox: shell commands are
  not inspected, and grok/kimi have no hooks to guard.
- **Save layout** — `w` writes the current fleets/grouping back to `aviary.toml`.
- **`aviary plan "<work>"`** — claude decomposes the work into independent sub-tasks and
  aviary opens one pane per task.
- **`aviary ctl …`** — a control bus: any process (or agent) can spawn/send/broadcast/
  note/kill live. Agents message each other through it.
- **Process hygiene** — agents are killed by **process group** on close (SIGTERM → SIGKILL,
  `nix::killpg`), so subprocess trees don't orphan; a `Drop` guard is the backstop.
- **`aviary clean`** — reap stale worktrees and (opt-in `--kill-orphans`) kill leftover
  agents, identified by a spawn registry (`.aviary/agents.jsonl`) — never an unrelated
  process that merely shares a cwd.

---

## Install

Requires a recent Rust toolchain (built on 1.96) and `git`.

```sh
git clone <this repo> ~/Downloads/work/aviary
cd ~/Downloads/work/aviary
cargo install --path . --bins        # installs `aviary` + `aviary-spike` to ~/.cargo/bin
```

`~/.cargo/bin` must be on your `PATH` (it usually is). Then `aviary` works from anywhere.

Config resolution: `./aviary.toml` → else `~/.config/aviary/aviary.toml` → else a helpful error.
To run from anywhere:

```sh
mkdir -p ~/.config/aviary && cp aviary.example.toml ~/.config/aviary/aviary.toml   # then edit
```

---

## Prerequisites — the agent CLIs

Aviary does **not** bundle any agent. It launches whatever CLI you name in `harness`
from your `PATH`, so you install the agents you want to use yourself. Only the ones your
config references need to be present.

| `harness` | binary on PATH | what it is | install (per vendor) |
|-----------|----------------|------------|----------------------|
| `claude`  | `claude` | Anthropic Claude Code | `npm i -g @anthropic-ai/claude-code` |
| `codex`   | `codex`  | OpenAI Codex CLI | `npm i -g @openai/codex` |
| `grok`    | `grok`   | xAI Grok CLI | per xAI docs — the binary must be named `grok` |
| `kimi`    | `kimi`   | Moonshot Kimi CLI | per Moonshot docs — the binary must be named `kimi` |
| `shell`   | `$SHELL` | a plain interactive shell (control case) | built in |
| *(any)*   | `<name>` | **any** CLI on your PATH | aviary just runs `<name>` |

Check what you have:

```sh
which claude grok kimi codex      # whichever you plan to use
```

Notes:

- **Each agent needs its own auth / API key** set up (per its vendor) before aviary can drive it.
- **Built-in launch quirks** (`harness.rs`): `claude` → task as prompt arg + `--permission-mode
  bypassPermissions` plus the write guard; `grok` → task as prompt arg + `--always-approve`; `kimi` → launched bare (the task
  is typed into its box); `shell` → `-i`. **Any other harness name is run bare** — aviary spawns
  that binary directly (handy for other agent CLIs; task isn't auto-passed for unknown ones yet).
- **Apple Silicon:** if aviary is launched from an x86_64 process (e.g. a Rosetta tmux server),
  children inherit x86_64 and arm64-only agents can crash. Launch aviary from a native arm64 shell.

---

## Quickstart

**Fastest:** `cd` into any git repo and run `aviary` — with no `aviary.toml` it opens a
cockpit with one scratch **shell** (no agent, no tokens). Add agents with `n` /
`aviary ctl spawn`, or `w` to save the layout. Or jump straight to a fleet with
`aviary plan "<what to build>"`. For a fixed, reusable fleet, write a config:

1. Copy and edit the config:

   ```sh
   cp aviary.example.toml aviary.toml      # set real `repo` paths
   ```

   ```toml
   [[fleets]]
   name = "frontend"
   description = "UI refactor"

     [[fleets.agents]]
     name = "scout"
     harness = "claude"        # claude | kimi | grok | shell
     description = "map the component tree"
     task = "list components importing the old Button"
     repo = "/path/to/your/repo"
   ```

2. Run:

   ```sh
   aviary                       # launch the cockpit
   aviary --config <path>       # explicit config
   aviary --dry-run             # headless: spawn, capture, report, exit (no TTY)
   ```

Each agent gets a worktree at `./.aviary/worktrees/<name>` on branch `aviary/<name>`.

---

## Keys

**Sidebar** (default — fleet list + focused preview):

| Key | Action |
|-----|--------|
| `↑↓` | move focus |
| `Space` | select / deselect agent |
| `a` | select / deselect the whole fleet |
| `n` | new group from the selected agents |
| `w` | save the current fleet/grouping back to `aviary.toml` |
| `Enter` | open the grid |
| `b` | broadcast a line to the selected agents |
| `c` | show the focused agent's check result and change log |
| `v` | run the focused agent's check now |
| `z` | sleep / wake the focused agent |
| `PgUp` / `PgDn` | scroll the pane's history |
| `Esc` | dismiss a failure / clear change log / clear selection |
| `Ctrl+Q` | quit |

**Grid** (tiles of the selected agents) — two sub-modes:

| Key | Action |
|-----|--------|
| `↑↓←→` / `1-9` | move the active pane (spatial) |
| `Enter` / `i` | **drive** the active pane (keys go to the agent) |
| `Esc` | dismiss a failure / stop driving → back to navigation, or back to the sidebar |
| `PgUp` / `PgDn` | scroll the active pane's history (navigation mode) |
| `b` | broadcast |
| `Ctrl+Q` | quit |

While **driving**, every key (incl. `Tab`, arrows) goes to the agent; `Esc` returns to
navigation; `Ctrl+Q` always quits.

---

## `aviary plan` — let claude split the work

```sh
aviary plan "add input validation to every API handler" [--repo P] [--harness claude]
aviary plan "..." --dry-plan            # print the decomposition, don't spawn
aviary plan "..." --no-clarify          # skip the interview, decompose straight away
aviary plan "..." --clarify             # force the interview even when piped/non-TTY
aviary plan --from tasks.json           # skip claude, load tasks from a file
```

**Clarify before decomposing.** When you run it interactively, `aviary plan` first lets
claude **read the codebase** and **interview you** — one question at a time, each with a
recommended answer — until it understands what you actually want. Press Enter alone to
accept a recommendation. Then it breaks the work into 2–6 **independent** sub-tasks. The
interview is skipped automatically for `--from`, `--dry-plan`, or when stdin isn't a TTY
(scripts and the `aviary-dev` skill), so those paths decompose in one shot.

aviary spawns one agent per task (own worktree + pane, description = what it does) and
opens straight into a tile-per-task grid. Navigate the panes to see each one work.

---

## `aviary ctl` — the control bus

A running cockpit tails `./.aviary/control.jsonl` and applies commands **live**. Only
commands sent while it is running count — lines left by an earlier session are not replayed.
A command that can't be carried out (unknown agent, failed spawn, bad JSON) shows as a red
`FAIL` row in the bus panel; `aviary ctl` itself gets no reply.
`aviary ctl` is the writer — call it from another shell, a script, or an agent:

```sh
aviary ctl spawn  --name helper --harness claude --task "..." --desc "..." [--fleet F] [--repo R]
aviary ctl send   --to alpha --text "git status"          # type a line into one agent
aviary ctl broadcast (--to a,b | --all) --text "rebase onto main"
aviary ctl note   --name alpha --desc "refactoring auth"  # update the pane's label
aviary ctl state  --name alpha --state running|blocked|idle|quiet|done|error   # self-report → triage
aviary ctl kill   --name beta
```

Because `send`/`broadcast` route into target panes, **agents coordinate through aviary**:
a worker that can run shell calls `aviary ctl send --to <teammate>` to message another agent,
or `note`/`state` to report progress. That is the fleet bus.

---

## The `aviary-dev` skill (Claude Code)

`~/.claude/skills/aviary-dev/SKILL.md` turns the above into a one-command parallel-dev loop.
Invoke with **"aviary dev"** or **`/aviary-dev`** and give it a task. Claude Code acts as the
**orchestrator** (it does not sit inside the TUI):

1. **Decompose** the task into disjoint sub-tasks → `tasks.json`.
2. **Launch** the cockpit in a separate tmux window: `aviary plan --from tasks.json`
   (the human watches the panes).
3. **Coordinate** via `aviary ctl` (spawn / send / broadcast / note).
4. **Verify** from each worktree (`git -C .aviary/worktrees/<name> diff --stat`).
5. **Merge** the `aviary/<name>` branches back one at a time, running tests between.

Roles: **Claude Code = conductor · aviary = watchable cockpit + process manager ·
`ctl` = bus · worker agents = the coders.**

---

## Design

Two-channel model (ADR-001):

- **Watch channel = PTY** — `tui-term` renders each agent's screen via a `vt100` parser.
  For the human to watch/drive live; small render glitches are tolerable.
- **Control channel = structured** — state, routing, and audit come from explicit signals
  (heuristics now: exit code + output-silence stall; structured `--output-format json`
  planned for v0.4), never from scraping the screen.

Module map:

| Module | Responsibility |
|--------|----------------|
| `config` | parse `aviary.toml` (fleets + legacy flat) |
| `harness` | per-harness launch quirks (claude/grok/kimi/shell) |
| `worktree` | `git worktree add -B` per agent (ADR-002: pool deferred) |
| `pty` | `PtySession`: spawn, vt100 capture, resize, activity/exit tracking, `Drop`-kill |
| `state` | `AgentState` (Running/Blocked/Idle/Quiet/Finished/Error) + triage rank |
| `guard` | `aviary guard`: PreToolUse hook fencing claude's file writes to its worktree |
| `keys` | crossterm key → PTY byte encoding |
| `grid` | pure grid geometry (tiling + spatial neighbour) |
| `app` | fleet state, selection, view mode, live `ctl` apply |
| `ui` | sidebar + grid + triage banner + change log |
| `planner` | claude decomposition for `aviary plan` |
| `control` | the `.aviary/control.jsonl` bus (`ctl` writer + tail reader) |

Decisions: `docs/decisions/adr-001..003`. Background: `docs/00-PRD.md`,
`docs/01-risk-research.md`, `docs/02-competitive.md`. Per-milestone notes: `docs/03..08`.

Locked stack: Rust · ratatui 0.30 · tui-term 0.3 · portable-pty 0.9 · vt100 0.16 ·
crossterm 0.29 · serde / toml / serde_json.

---

## Roadmap

Shipped through v0.4:
- **v0.3 — process hygiene** ✅: process-group kill-tree, registry-based `aviary clean`.
- **v0.4 — accurate state** ✅: claude reports state via lifecycle **hooks → bus** (chosen
  over headless `stream-json` to keep the interactive PTY; see `docs/decisions/adr-004`).

Bus limits: `ctl spawn` only accepts a name of letters/digits/`-`/`_`, one of the built-in
harnesses, and a repo this cockpit was started with. Agents can write to the bus, so state
and cost on it are self-reported.

Still open:
- **`check_feedback`** (typing a failed check back into the agent) — cut for now: it loops
  by construction and needs a retry cap first.
- **Start asleep / sleep on quit** — relaunch resumes immediately; there is no way yet to
  bring a fleet back without waking all of it.
- **Guard and claude's memory folder** — the write guard still allows any project under
  claude's `projects/`, not only the agent's own.
- **grok/kimi accurate state** — they expose no hooks, so this needs an opt-in headless
  mode (loses their live UI); deferred until needed.
- **`trait Harness`** — deferred until a second structured channel exists to generalize from.
- **v1+**: warm worktree pool, persisted plans, deeper autonomous coordination.

---

## Development

```sh
cargo build              # lib + `aviary` + `aviary-spike`
cargo test               # unit tests (grid nav, state derive, planner, control)
cargo clippy --all-targets
aviary --dry-run         # headless smoke test of the launch path
aviary-spike claude      # the standalone v0.0 render spike (single agent)
```

Personal-use scope discipline: if a feature is "might use it", it does not go in v0.
