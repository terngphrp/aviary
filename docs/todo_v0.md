# TODO v0 — Aviary (personal-use, build fresh, wedge-first)

> เป้า v0: **ตัวที่ "ฉันใช้จริงทุกวัน"** ไม่ใช่ product ที่ขายได้ → บางที่สุดที่ยังแก้ pain
> pain ที่จะแก้: *รัน agent หลายตัวขนานแล้ว (1) ไม่รู้ตัวไหนต้องการเรา (2) ไม่รู้มันแก้อะไร (3) orphan process เกลื่อน*
> stack: Rust + ratatui + tui-term + portable-pty + vt100 + sysinfo + process-wrap

---

## Guardrails (personal-use)
- ❌ ไม่ทำ: web UI, team/multi-user, marketplace, plugin system, fancy config
- ❌ เลื่อน: fleet bus (Grove มีแล้ว, ไม่ใช่ pain ตอนใช้คนเดียว), orchestrator อัตโนมัติ, ครบ 5 harness
- ✅ ทำเฉพาะ: multiplex + triage(ADHD) + change-log(audit) + cleanup(hygiene) สำหรับ harness ที่ฉันใช้จริง (claude, kimi, grok)
- กฎเหล็ก: ถ้า feature ไหน "อาจจะใช้" → ไม่ทำใน v0

---

## v0.0 — Spike (make-or-break) ✅ build + capture proven · visual TTY pass pending → see `03-spike-v0.0-findings.md`
- [x] `tui-term` + `portable-pty`: stack compiles (tui-term 0.3.4 ↔ ratatui 0.30.1 — version hell closed)
- [x] PTY + vt100 capture proven (`aviary-spike --probe date` captured exactly)
- [x] agents spawn into the PTY (claude + grok procs confirmed live)
- [ ] **visual go/no-go** (human, real terminal): render not garbled + keys + resize, in Ghostty/iTerm2/Apple Terminal
- artifact: `src/bin/spike.rs` (`aviary-spike` binary)

## v0.1 — Walking skeleton (เห็น + สลับ) ✅ built + headless-verified · visual pass pending → see `04-v0.1-walking-skeleton.md`
- [x] spawn agent ใน PTY (`PtySession`, Drop-kill guard; full `process-wrap` kill-tree → v0.3)
- [x] launch ใน worktree แยก (`git worktree add -B`, idempotent — ADR-002)
- [x] config ง่าย ๆ: `aviary.toml` = list ของ {name, harness, task, repo}
- [x] ratatui layout: overview (ซ้าย list + preview) + zoom (focused agent PTY)
- [x] key: สลับ agent (Tab/↑↓), zoom (Enter/z) / unzoom (Ctrl+B), ส่ง key เข้า agent ที่ focus
- [ ] รันใน Ghostty/iTerm2 ได้จริง (visual — same gate as v0.0)

## v0.2 — The wedge (จุดที่ไม่มี tool ไหนให้ฉัน) ← หัวใจ ✅ built (`df3fb59`) · visual TTY pass pending → see `06-wedge-triage-stall-changelog.md`
- [x] **Triage home "Top-N ที่ต้องการคุณ"** — จัดอันดับ agent: waiting-input > stuck > done > running (`state.rs`)
- [x] **stall detection** — จับ "นิ่งมา X นาที" ต่อ agent (heuristic 45s: ไม่มี output ใหม่ → `state::STALL`)
- [x] **per-agent change log** — `git diff main...<branch>` ของ worktree (`changelog.rs`) → key `c` เปิด diff panel
- [x] **tiered notification** — banner `⚠ N need you` (waiting/stuck/fail), running เงียบ
- [x] calm UI: layout คงที่, glanceable
- [ ] รันใน Ghostty/iTerm2 ได้จริง (visual gate — ยังไม่เคยเห็นบน TTY จริง)

## v0.2+ — Fleets / grid / plan / ctl (เกินสเปกเดิม, built) ✅ → see `05-fleets-grid.md`, `07-plan-orchestrator.md`, `08-control-bus-and-skill.md`
- [x] adaptive grid (1/2/4/N panes), spatial 2D navigation, modal grid (`grid.rs`)
- [x] runtime grouping (`n`) + multi-select broadcast
- [x] `aviary plan "<work>"` — claude แตกงานเป็น fleet (pane ต่อ task) (`planner.rs`)
- [x] `aviary ctl` control bus — spawn/kill/send เข้า cockpit ที่รันอยู่ (`control.rs`)
- [x] `aviary-dev` skill — orchestrate parallel dev ผ่าน cockpit
- [x] persist runtime grouping/fleets กลับไป `aviary.toml` (`config.rs` save + round-trip test)
- [x] bus event log panel ใน UI (โชว์ traffic จาก `ctl`) (`control.rs` read + `ui.rs` panel)
- [x] per-task harness override ใน `aviary plan --from` (`PlannedTask.harness`)
- [x] workers รัน acceptEdits + dev-loop allowlist (cargo/git/aviary), escalate นอก loop ผ่าน triage (`harness.rs`)

## v0.3 — Process hygiene (เก็บกวาดเอง) ✅ built (dogfooded via aviary parallel fleet) · visual TTY pass pending
- [x] **auto kill process-tree** ตอนปิด agent/worktree — process-group SIGTERM→SIGKILL via `nix::killpg` (`pty.rs`)
- [x] **daemonless cwd-scan** (`sysinfo`) — `aviary clean` หา process ใน worktree ก่อนลบ (`clean.rs`)
- [x] graceful (SIGTERM รอ ~500ms) แล้ว force SIGKILL; Drop guard ยังเป็น backstop
- [x] `aviary clean` — เก็บ worktree ค้าง + (opt-in `--kill-orphans`) ฆ่า orphan
      orphan-kill ใช้ **PID registry** (`.aviary/agents.jsonl` — cockpit จด pid ที่ spawn ทุกตัวที่ `spawn_into_fleet`) ไม่ใช่เดาจาก cwd. ฆ่าเฉพาะ pid ที่ (a) อยู่ใน registry + (b) worktree กำลังลบ + (c) cwd ปัจจุบันยังยืนยัน (กัน pid-reuse) + `--kill-orphans`. process ที่ไม่อยู่ใน registry (เช่น MCP server) report แล้วปล่อยไว้
      เหตุ: เดิมเดาจาก cwd → lsof ยืนยันว่า MCP (oracle-v2/chroma) cwd อยู่ใน worktree จริง → bare-cwd kill จะฆ่ามัน (`src/registry.rs`)
- [x] **verify เชิงฟังก์ชัน (headless)** — kill-tree ฆ่าทั้ง process-group จริง: agent spawn grandchild (backgrounded sleep) → หลัง aviary kill ทั้งลูก+หลานตาย (killpg ถึง pgid==childpid) → see `09-verification-runbook.md` §A
- [ ] **TTY pass (human)** — render/keys/resize, triage banner, `c` change-log, grid spatial nav, bus-log panel, persist-on-exit, claude/grok ตัวจริง spawn node/python แล้ว Ctrl+Q ไม่เหลือ orphan

## Follow-ups จาก code review (2026-06-13) — ไม่บล็อก แต่ควรเก็บ
- [x] `forget_worktrees` ลบ registry เฉพาะ worktree ที่ลบสำเร็จจริง (กัน registry corruption ตอน partial fail)
- [x] `kill_targets_now` SIGKILL probe ทั้ง group (killpg signal None) ไม่ใช่แค่ leader (กันหลานรอด)
- [x] **HIGH** live `ctl kill` ไม่ block TUI แล้ว — `kill_nonblocking` SIGTERM ทันที + detached thread SIGKILL หลัง grace (`pty.rs`/`app.rs`); Drop ยังเป็น blocking backstop ตอน exit (verified: alpha หายทันที, escalation ฆ่าจริง)
- [x] **HIGH** `render_buslog` อ่านจาก in-memory ring (`App.bus`, push ใน `apply`) ไม่แตะ filesystem บน render path แล้ว — ตัด `current_dir()` ออก (verified: panel โชว์ note/send/state/kill)
- [x] **MED** `save_layout` เขียน path ที่โหลดมา (App เก็บ `config_path`; plan → fallback `base/aviary.toml`)
- [x] **MED** clean kill grace = `ORPHAN_GRACE` 3s (มี comment เทียบ pty 4s) แทน magic 500ms
- [x] **MED** `terminate_tree` double-call หายเอง — ลบ `PtySession::kill()` ที่ไม่มีใครเรียก, Drop เป็น caller เดียว
- [x] **MED** PID-reuse window ปิดเกือบ 0 — reorder kill ก่อน remove worktree (snapshot→kill gap เล็กลง + removal สะอาดขึ้น)
- [x] **LOW** harness `--allowedTools` comment แม่นขึ้น
- ข้ามโดยตั้งใจ (ไม่ใช่บั๊ก): shutdown poll overshoot 1 interval (มี post-loop check แล้ว), `System::new_all()` cost (one-shot CLI ยอมรับได้)

## v0.4 — Accurate state ✅ (claude via hooks→bus) · verified end-to-end
เลือก **hooks→bus** แทน stream-json (decision 2026-06-13): คง interactive PTY UI + single process + ใช้ bus เดิม
- [x] claude control channel = **lifecycle hooks → `aviary ctl state`** (`harness.rs::state_hooks_settings` ผ่าน `--settings` JSON):
      SessionStart/UserPromptSubmit→running, Notification/Stop→idle. Finished/Error ยังมาจาก process exit
      verified: claude จบ turn → Stop hook → triage เด้ง "needs you" ทันที (ไม่รอ 45s)
- [x] `aviary ctl` resolve control file ผ่าน git common-dir → hook ใน worktree เขียนเข้า .aviary repo หลัก (`main.rs::ctl_base`)
- [x] `state()` precedence: process exit > hook state > heuristic; "running" ที่เงียบเกิน STALL → idle (กัน hook ที่หาย)
- ✅ **accepted limitation**: grok/kimi อยู่บน heuristic (45s) — ตรวจ `grok`/`kimi --help` แล้ว **ทั้งคู่ไม่มี hooks** (มีแค่ headless `--output-format stream-json` / `kimi acp`). hooks→bus จึงเป็น **claude-only โดยธรรมชาติ** ไม่ใช่ "ยังไม่ทำ". จะให้ grok/kimi state แม่นได้ต้อง headless = เสีย interactive UI ซึ่งปฏิเสธไปแล้ว (decision 2026-06-13). คงไว้บน heuristic — ทำงานได้, triage หยาบกว่าเฉพาะ 2 ตัวนี้
- [ ] (ถ้าอยากได้จริง) headless mode **opt-in ต่อ agent** สำหรับ grok/kimi — render event stream เอง; งานใหญ่, รอจนจำเป็น
- [ ] `trait Harness` — **ยัง defer** (ADR-003): มี control channel เดียว (claude hooks), provider อื่นไม่มี hooks → ยัง generalize ไม่ได้อย่างซื่อสัตย์

## `aviary plan` v2: clarify-before-decompose ✅ (2026-06-13) · verified end-to-end
- [x] `planner::clarify_and_plan` — interview loop: claude อ่าน codebase (read tools) แล้วถาม
      user ทีละคำถาม พร้อม recommendation จนเข้าใจ → แล้วค่อย decompose เป็น fleet (`PlannerStep` Ask/Plan, `MAX_ROUNDS`)
- [x] default = interview เมื่อ stdin เป็น TTY (มีคนตอบ); skip ถ้า `--from`/`--dry-plan`/ไม่ใช่ TTY (skill/script)
- [x] `--clarify` บังคับเปิด (อ่าน stdin แม้ไม่ใช่ TTY) · `--no-clarify` บังคับปิด · Enter เปล่า = รับ recommendation
- verified: ถาม claude "add --version flag" → claude อ่าน main.rs จริง (รู้ว่า hand-roll arg parsing) → ถามคำถามอิงโค้ด → plan แม่นกว่า one-shot

## เลื่อนไป v1+ (ถ้าใช้จริงแล้วยังอยากได้)
- worktree pool อุ่น ๆ แบบ treehouse (v0 ใช้ worktree ตรง ๆ พอ)
- fleet bus (gist/fail/decision) — รื้อ fleet-demo มาใส่
- orchestrator mode (Opus แตกงานอัตโนมัติ)
- action log + decision log แบบเต็ม

---

## เกณฑ์ "v0 สำเร็จ" (ใช้เอง)
1. เปิด aviary → รัน 3 agent (claude+kimi+grok) ใน worktree แยก โดยไม่ต้องเปิด tmux เอง
2. กลอกตาดู home แวบเดียว รู้ว่าตัวไหนต้องการเรา < 3 วินาที
3. ดูได้ว่าแต่ละ agent แก้ไฟล์ไหน โดยไม่ต้อง `git` เอง
4. ปิดแล้วไม่มี orphan process / worktree ค้าง
5. **ฉันเลือกใช้มันแทนการเปิด tmux เองจริง ๆ** ← ตัวชี้วัดเดียวที่สำคัญ
