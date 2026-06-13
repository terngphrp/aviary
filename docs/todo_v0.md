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

## v0.2 — The wedge (จุดที่ไม่มี tool ไหนให้ฉัน) ← หัวใจ
- [ ] **Triage home "Top-N ที่ต้องการคุณ"** — จัดอันดับ agent: waiting-input > stuck > done > running
- [ ] **stall detection** — จับ "นิ่งมา X นาที" ต่อ agent (เริ่มจาก heuristic: ไม่มี output ใหม่)
- [ ] **per-agent change log** — `git diff main...<branch>` ของ worktree แต่ละตัว → หน้า "agent นี้แก้อะไร" (diff stat + ไฟล์)
- [ ] **tiered notification** — เฉพาะ waiting/stuck/fail ที่เด้ง, running เงียบ
- [ ] calm UI: layout คงที่, palette สงบ, glanceable (อ่านแวบเดียวรู้เรื่อง)

## v0.3 — Process hygiene (เก็บกวาดเอง)
- [ ] **auto kill process-tree** ตอนปิด agent/worktree (`process-wrap` kill + รอ wait)
- [ ] **daemonless cwd-scan** (`sysinfo`) — รู้ว่า worktree ไหนยังมี process อยู่ ก่อนลบ
- [ ] graceful (SIGTERM รอ 3-5s) แล้ว force; Drop guard กัน panic ลืมฆ่า
- [ ] `aviary clean` — เก็บ worktree ค้าง + ฆ่า orphan

## v0.4 — Accurate state (ถ้า heuristic ไม่พอ)
- [ ] control channel จริง: `claude --output-format stream-json` parse event → state แม่น (แทน heuristic stall)
- [ ] `kimi acp` (ACP/JSON-RPC) ถ้าคุ้ม
- [ ] `trait Harness { send_task / next_event / get_state }`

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
