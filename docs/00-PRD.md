# Aviary — PRD v0.1

> **ชื่อ:** Aviary — *กรงนกที่คุมฝูง agent* (เดิม codename Canopy — เปลี่ยนเพราะชนชื่อ ดู `01-risk-research.md` Tier 6)
> Status: Planning — decisions locked (ดู §0)
> Date: 2026-06-13

---

## 0. DECISIONS LOCKED (2026-06-13)

| เรื่อง | ตัดสิน | เหตุผล |
|---|---|---|
| **ชื่อ** | **Aviary** | Canopy ชน (Julien Simon macOS app + crate) |
| **เป้าหมาย** | **ใช้เองเป็นหลัก** (personal tool) | → competitive ไม่ใช่ตัวตัดสิน, คุมขอบเขตให้แคบ, สร้าง slice ที่ใช้จริง |
| **approach** | **build fresh** (Rust) นำด้วย wedge | daemonless/kill-tree เป็น architectural ไม่ใช่ bolt-on; AoE เป็น reference |
| **positioning** | **calm cockpit + เก็บกวาดเอง + audit ลึก** | bus/cross-harness/worktree = commodity (Grove ทำแล้ว); wedge = ADHD(G)+hygiene(B/C)+audit(H) |
| **rendering** | two-channel (structured control + PTY watch) | ADR-001 |
| **control UI** | Rust TUI (ratatui) | terminal-native, รันใน Ghostty/iTerm2/... |

> **หมายเหตุ personal-use:** เนื่องจากใช้เอง → ตัด feature ที่ไม่ได้ใช้ทุกวันออกจาก v0 (เช่น web UI, team, marketplace). bus เลื่อนทีหลัง (Grove มีแล้ว, ไม่ใช่ pain หลักของการใช้คนเดียว). ดู `todo_v0.md`

---

## 1. หนึ่งบรรทัด

**Canopy คือ mission-control แบบ ADHD-friendly สำหรับ fleet ของ AI coding agent — รันใน terminal ไหนก็ได้ (Ghostty / iTerm2 / Terminal / Alacritty / kitty), agent คุยกัน-สั่งได้, ดูสด, และมี audit log ว่าแต่ละตัวแก้อะไรไปบ้าง.**

Rust binary เดียว. ไม่มี daemon. รันแบบ `canopy` ใน terminal เหมือนรัน `treehouse` หรือ `vim`.

---

## 2. ปัญหา (ทำไมต้องมี)

ตอนนี้ถ้าจะให้ AI หลายตัวช่วยเดฟพร้อมกัน เราต้อง:
- เปิดหลาย terminal/tmux pane เอง, จำเองว่าตัวไหนทำอะไร
- ไม่มีทางให้ agent คุยกัน (ตัวนึงเจอบัค อีกตัวไม่รู้ → เดินซ้ำรอยพัง)
- ไม่มี audit ว่าใครแก้ไฟล์ไหน (review ยาก, เชื่อใจยาก)
- **overwhelm**: ดู 5 agent พร้อมกัน = working memory ระเบิด, ลืมตัวที่ค้าง, ไม่รู้ตัวไหนต้องการเรา

**Core insight:** การคุม agent หลายตัวพร้อมกัน = ปัญหา executive-function/working-memory ตรง ๆ → ออกแบบด้วย **ADHD design lens** ไม่ใช่ของแถม แต่เป็น**จุดยืนของ product**.

> Canopy = **executive-function prosthetic สำหรับ AI agent fleet** — ทำหน้าที่ allocate attention, track state, monitor time แทนสมองที่ล้นจากการดูหลาย stream.

---

## 3. ค้นพบที่ทำให้ product นี้ "มีช่อง"

| มีอยู่แล้ว | ทำอะไร | ช่องว่าง |
|---|---|---|
| **treehouse** (Go, kunchenguid) | pool ของ worktree อุ่น ๆ สำหรับ agent ขนาน | แค่ isolation engine — ไม่มี UI, ไม่มีให้ agent คุยกัน, ไม่ดูสด |
| **lavish-axi** (Node, kunchenguid) | human review surface สำหรับ HTML artifact | เพื่อ review *artifact* ไม่ใช่คุม *agent fleet* |
| **dmux** (tmux wrapper) | จัด pane หลาย agent | ไม่มี isolation, ไม่มี bus, ไม่มี audit, ไม่มี ADHD design |
| **Claude DevFleet** | dispatch parallel agents | cloud/worktree dispatch — ไม่ terminal-native, ไม่ cross-harness |

**ยังไม่มีใครรวม:** isolation engine + cross-harness fleet bus + ADHD control surface + audit log ในตัวเดียว terminal-native. นี่คือ Canopy.

---

## 4. กลุ่มผู้ใช้ + Jobs To Be Done

**Primary:** solo dev / นัก vibe-coder ที่ใช้ AI agent หลายตัวช่วยเดฟ (Claude Code / Codex / Grok / Kimi / OpenCode) และอยากคุมจาก terminal เดียว

**JTBD:**
- "เมื่อฉันมีงานที่แตกเป็นหลายส่วน ฉันอยากปล่อย agent หลายตัวทำขนาน แล้วดูได้ว่าใครติด ใครเสร็จ โดยไม่ต้องจำเอง"
- "เมื่อ agent ตัวหนึ่งเจอบัค/ตัดสินใจ design ฉันอยากให้ตัวอื่นรู้ทันที จะได้ไม่ทำขัดกัน"
- "เมื่อ agent เสร็จ ฉันอยากเห็นทันทีว่ามันแก้ไฟล์ไหนบ้าง ก่อนจะเชื่อใจ merge"
- "เมื่อฉันเหนื่อย/สมาธิแตก ฉันยังต้องคุม fleet ได้ ด้วยการกลอกตาดูแวบเดียว + กดปุ่มเดียว"

**Secondary (later):** ทีมเล็ก, agent framework builders

---

## 5. Goals / Non-Goals

### Goals (v1)
- รันใน terminal มาตรฐานใด ๆ (ไม่ผูกกับ tmux, ไม่ต้องลง terminal พิเศษ)
- จัดการ fleet ของ agent ต่างยี่ห้อ (Claude/Codex/Grok/Kimi/...) แต่ละตัวใน worktree แยก
- shared bus: agent คุยกันได้ (gist/fail/decision/ask) + คนสั่งงาน agent ได้
- ดู agent ตัวใดสด ๆ ได้ (embed PTY) + overview แบบ ADHD (Top-3-needs-you)
- audit log: action log + change log (git diff ต่อ agent) + decision log
- daemonless, crash-safe (ตาม treehouse philosophy)

### Non-Goals (v1)
- ไม่ทำ cloud/remote orchestration (local-first)
- ไม่ใช่ CI/CD, ไม่ใช่ตัวแทน git host
- ไม่ reimplement agent เอง — Canopy *ขับ* agent CLI ที่มีอยู่ (เหมือนที่ demo ขับ kimi/grok/claude ผ่าน PTY)
- ไม่ทำ semantic merge ของ edit บนไฟล์เดียวกัน (= ขอบเขตของ deLM; Canopy integrate ได้ภายหลัง)
- v1 ยังไม่ทำ web UI (TUI ก่อน — ดู ADR ที่จะตามมา)

---

## 6. สถาปัตยกรรม (3 ชั้น, Rust binary เดียว)

```
┌──────────────────────────────────────────────────────────────┐
│  ชั้น 3 — CONTROL SURFACE  (ratatui TUI, ADHD-designed)        │
│   • Home = "Top 3 ที่ต้องการคุณ" (ไม่ใช่ grid 5 ตัว)            │
│   • zoom เข้า agent → embed PTY ดูสด/คุยตรง                    │
│   • one-button approve/redirect/pause · undo · stall alert     │
├──────────────────────────────────────────────────────────────┤
│  ชั้น 2 — FLEET COORDINATION  (bus + orchestrator)             │
│   • shared bus: gist / fail / decision / ask / done (JSONL)    │
│   • orchestrator (Opus หรือ human) แตกงาน + route              │
│   • cross-harness adapter (Claude/Codex/Grok/Kimi/OpenCode)    │
├──────────────────────────────────────────────────────────────┤
│  ชั้น 1 — ISOLATION ENGINE  (treehouse-like, ใน Rust)          │
│   • warm worktree pool · flock + cwd-scan · subshell lifecycle │
│   • แต่ละ agent = 1 worktree = 1 git branch = 1 change-set     │
└──────────────────────────────────────────────────────────────┘
        ↕ ทุกชั้นเขียน/อ่าน  .canopy/  (state + bus + logs)
```

**ทำไม Rust:** binary เดียว เร็ว ไม่ต้องมี node/go runtime, ownership เหมาะกับ PTY + process management, daemonless fits.

**Terminal-native (ตอบโจทย์ Ghostty/iTerm2/...):** Canopy เป็น TUI ที่ render ผ่าน ANSI/VT มาตรฐาน (ratatui + crossterm) → รันในอะไรก็ได้ที่เป็น terminal เหมือน `vim`/`htop`/`treehouse` ไม่ต้องการ feature เฉพาะของ terminal ตัวใด.

---

## 7. ฟีเจอร์หลัก (map กับสเปคที่ขอ)

### 7.1 รันใน terminal ไหนก็ได้ (เหมือน treehouse) ✅
- ratatui + crossterm → ANSI มาตรฐาน, ทดสอบ Ghostty / iTerm2 / Apple Terminal / Alacritty / kitty / WezTerm
- ไม่ผูก tmux (แต่ "เปิดใน tmux ก็ได้" — Canopy ทำงานเป็น process เดียว)

### 7.2 agent คุยกันได้ ✅ — Fleet Bus
- bus = append-only JSONL ที่ `.canopy/bus.jsonl` (ต่อยอดจาก fleet-demo ที่ proof แล้ว)
- message type มีโครงสร้าง (deLM discipline): `gist` (ความรู้ที่ใช้ต่อได้) / `fail` (ทางที่พัง อย่าไปซ้ำ) / `decision` (สัญญาที่ทุกตัวต้องตาม) / `ask` (ถามกลับ) / `done`
- agent อ่าน digest ของ bus (ไม่ใช่ raw) ก่อนทำงาน → ไม่เดินซ้ำรอยที่เพื่อนพังมาแล้ว
- Canopy inject "bus protocol" ให้ agent ผ่าน adapter (เหมือน `.fleet/post.sh` แต่เป็น `canopy post`)

### 7.3 สั่งงาน agent ได้ ✅
- จาก TUI: เลือก agent → พิมพ์คำสั่ง → ส่งเข้า PTY ของ agent นั้น (เหมือน `tmux send-keys` แต่ใน UI)
- orchestrator mode: ตั้ง Opus เป็นหัวหน้า แตกงานลง bus → workers หยิบไปทำ (hub-and-spoke)
- peer-to-peer: agent post `ask` → Canopy route ให้ peer/Opus → ตอบกลับ

### 7.4 user ดูได้ ✅
- **Overview (home):** "Top 3 ที่ต้องการคุณ" + สถานะย่อทุก agent (1 บรรทัด/ตัว)
- **Zoom:** กดเข้า agent → embed PTY เต็มจอ ดู agent ทำงานสด ๆ + คุยตรง (Esc กลับ overview)
- ไม่บังคับดูทุกตัวพร้อมกัน (grid = โหมด expand ไม่ใช่ default — ADHD principle #1)

### 7.5 logs / audit — แต่ละ agent ทำอะไร แก้อะไร ✅ (สเปคที่คุณเน้น)
audit แยก 3 มิติ:
| log | เก็บอะไร | มาจากไหน |
|---|---|---|
| **Action log** | agent ทำ action อะไร เมื่อไหร่ (อ่านไฟล์/รันคำสั่ง/post bus) | บันทึกจาก adapter + bus |
| **Change log** | **agent แก้ไฟล์ไหนบ้าง** (diff) | `git diff` ของ branch ใน worktree ของ agent นั้น |
| **Decision log** | gist/fail/decision ที่ agent ประกาศ | bus, filter by type |
- เพราะแต่ละ agent อยู่ใน **worktree แยก + branch ของตัวเอง** → "agent นี้แก้อะไร" = `git diff main...feature/<agent>` ตรง ๆ ชัดเจน ไม่ปนกัน
- TUI มีหน้า "Activity" ต่อ agent: timeline ของ action + diff stat (+12 −3 ใน 2 ไฟล์) + decisions
- ทุกอย่าง persist ใน `.canopy/logs/<agent>/` → review ย้อนหลังได้แม้ปิดโปรแกรม

---

## 8. ADHD design — baked into UX (ไม่ใช่ของแถม)

หลัก 6 ข้อที่ research ชี้ว่าสำคัญสุดสำหรับ control UI หลาย agent (ที่มา: GOTDAH note + Seery 2025 + ADHD design notes ใน vault):

1. **Single focus + "Top 3 ที่ต้องการคุณ"** → home ตอบคำถามเดียว: *ตัวไหนต้องการเรา + ตัดสินใจอะไร 1 อย่าง*. grid 5 ตัว = expand state
2. **Externalize state เป็นข้อความเห็นตลอด** → ทุก agent โชว์ step ปัจจุบัน + รออะไรอยู่ → สลับ context กลับมาไม่ต้องจำ
3. **Tiered interruption** → เฉพาะ blocking (ติด input / พัง) เท่านั้นที่เด้ง, progress สะสมเงียบ ๆ → กัน alarm fatigue
4. **One-button act + feedback ทันที + undo** → approve/redirect/pause ปุ่มเดียว, เห็น state เปลี่ยนทันที, undo ได้
5. **Time-blindness aid + stall detection** → "รัน 18m / นิ่ง 8m — อาจค้าง" ต่อ agent
6. **ใช้ได้ตอนพลังงานต่ำ** → calm, glanceable, ไม่ต้องอ่านเยอะ, ไม่ flashing — ถ้าต้องโฟกัสก่อนถึงใช้ได้ = fail

design tone: "โครงนุ่ม ๆ ช่วยสมองที่ล้น" ไม่ใช่กำแพง NASA mission-control. calm palette, generous spacing, layout คงที่ (agent N อยู่ที่เดิมเสมอ).

---

## 9. Technical design notes

### 9.1 Canopy เป็น terminal multiplexer + orchestrator
- ใช้ `portable-pty` spawn agent CLI แต่ละตัวใน PTY แยก, parse ANSI ด้วย `vt100`/`wezterm-term` เพื่อ render เป็น pane ใน ratatui
- คือ "dmux + treehouse + bus + ADHD overlay" ในตัวเดียว แต่ terminal-native ไม่ใช่ tmux wrapper
- เก็บ scrollback ต่อ agent → ใช้ทำ action log ได้ส่วนหนึ่ง

### 9.2 ส่วนยากที่สุด (มาจาก research treehouse)
| ส่วน | ความยาก | แนวทาง Rust |
|---|---|---|
| สแกน cwd ของ process ข้าม OS (in-use detection) | 🔴 | `sysinfo` + per-OS (Linux `/proc`, macOS `libproc`, Win) |
| ฆ่า process tree ที่ค้าง | 🔴 | signal tree (unix) / job object (win) |
| จอง slot atomic ใต้ flock | 🟡 | `fs2`/`nix::flock`, ถือ lock สั้นสุด |
| PTY + ANSI parse + resize | 🟡 | `portable-pty` + `vt100` |
| subshell/agent lifecycle + cleanup ตอน SIGKILL | 🟡 | failure-mode handling เยอะ |

### 9.3 daemonless (ตาม treehouse philosophy)
- ไม่มี background process; state ทั้งหมดใน `.canopy/` + flock
- "agent กำลังทำงาน" = process ของมันยังอยู่ (สแกนเอา) ไม่ใช่ daemon ถือ lease
- crash-safe: Canopy ตาย → agent processes ยังอยู่ (หรือเลือก attach กลับ), เปิดใหม่ derive state จาก disk

### 9.4 .canopy/ layout (ร่าง)
```
.canopy/
  state.json         # fleet state: agents, worktrees, status
  bus.jsonl          # shared bus (gist/fail/decision/ask/done)
  state.lock         # flock
  logs/
    <agent>/
      action.jsonl   # action timeline
      changes.diff   # snapshot ล่าสุดของ git diff
      session.log    # PTY scrollback
```

### 9.5 cross-harness adapter
- แต่ละ harness มี: คำสั่ง launch, วิธีส่ง prompt (arg vs type-in), flag auto-approve, วิธี detect "เสร็จ/รอ input"
- adapter ทำให้ orchestrator สั่งทุกตัวด้วย interface เดียว (จาก demo: kimi=type-in, grok=`--always-approve`, claude=`--permission-mode acceptEdits`)

---

## 10. MVP / Phases

### v0 — Proof (terminal multiplexer + bus + 1 worktree/agent)
- launch agent ใน PTY, render หลาย pane ใน ratatui, สลับ/zoom
- bus.jsonl + `canopy post` + digest
- overview "Top 3" + per-agent status line
- ทดสอบใน Ghostty + iTerm2 + Terminal
- *(ยัง: worktree pool แบบ manual, audit แบบง่าย)*

### v1 — Isolation + Audit
- worktree pool เต็ม (treehouse-like) + cwd-scan in-use detection
- change log = git diff ต่อ branch, Activity view
- stall detection + tiered notification
- one-button act + undo

### v2 — Orchestration + polish
- orchestrator mode (Opus แตกงานอัตโนมัติ)
- peer ask/answer routing
- adapter ครบ 5 harness
- deLM integration (same-file co-edit) — optional

### v3 — (ตาม ADR ภายหลัง)
- web UI ทางเลือก (server layer portable อยู่แล้ว)
- team / shared fleet

---

## 11. Success metrics
- เปิด fleet 3 agent + คุมจบงานได้โดยไม่ต้องเปิด tmux เอง
- "เวลาเฉลี่ยในการรู้ว่าตัวไหนต้องการเรา" < 3 วินาทีหลังเปิด home
- review ได้ว่าแต่ละ agent แก้อะไร โดยไม่ต้อง `git` เอง
- ใช้ได้ตอนเหนื่อย (subjective; ทดสอบกับตัวเอง)

---

## 12. Risks + open questions

> **อัปเดต 2026-06-13:** จุดเสี่ยงเทคนิคปิดครบ — ดูผลเต็มใน [`01-risk-research.md`](01-risk-research.md). สรุป:

- ✅ **PTY + TUI-ซ้อน-TUI** — GO. stack: `tui-term`+`portable-pty`+`vt100` (prior art: tui-term, mprocs, zellij, tuimux)
- ✅ **state detection (kimi permission ฯลฯ)** — GO. ใช้ headless/structured (stream-json / ACP), ไม่ scrape — ดู ADR-001
- ✅ **in-use detection ข้าม OS** — GO. `sysinfo` `Process::cwd()`
- ✅ **kill process tree** — GO. `process-wrap`
- ✅ **arch/Rosetta** — GO. `arch -arm64` prefix ตอน spawn
- ❌ **ชื่อ "Canopy" ชน** — ต้องเปลี่ยน (ชนกับ macOS app ของ Julien Simon ที่ทำ parallel Claude Code + worktree ตรง use case). candidate: **Aviary / Thicket / Warren**
- ⚠️ **ความหนาแน่นคู่แข่ง (เสี่ยงที่เหลือ = กลยุทธ์)** — Grove, maestro-tui, Canopy(Julien) ใกล้มาก → ต้อง deep-dive ตัดสิน **build vs fork vs contribute** ก่อน commit
- (เชิงขอบเขต) deLM = co-edit ระดับ symbol; Canopy = fleet ระดับ task/worktree — แยกให้ชัด อย่าทับ

---

## 13. Positioning (หนึ่งประโยค)
> treehouse ให้ที่อยู่, lavish ให้ตาดู, dmux ให้ pane — **Canopy ให้ทั้งหมดในที่เดียว terminal-native, ออกแบบมาเพื่อสมองที่กำลังคุม AI 5 ตัวพร้อมกัน.**

---

## ภาคผนวก — ที่มาของ research
- treehouse mechanics: investigation report (Go, kunchenguid, daemonless pool, flock+cwd-scan)
- lavish mechanics: investigation report (Node/Express, file-path session key, long-poll queue, TOON)
- ADHD design: GOTDAH learn note + Alice vault ([[ADHD-Friendly App Design Principles]], [[Seery 2025 - Adult ADHD App Real-World User Experiences - Themes and Findings]])
- fleet bus: proven ใน `~/Downloads/work/fleet-demo` (grok+kimi ประสานผ่าน bus, Opus review PASS)
