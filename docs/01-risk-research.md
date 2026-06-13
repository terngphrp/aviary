# Risk Research — ผลปิดจุดเสี่ยง (2026-06-13)

> สถานะรวม: **8/8 ปิดได้ → Go ทุกข้อเทคนิค** เหลือ **ชื่อ (ต้องเปลี่ยน)** + **ความหนาแน่นของคู่แข่ง (กลยุทธ์)**
> ที่มา: research pass โดย user (prior art + crate survey 2026)

---

## Tier 1 — TUI-ซ้อน-TUI (PTY embed) → ✅ GO (production-viable)

มี prior art mature, ไม่ใช่แค่ทฤษฎี:
- **`tui-term`** crate — ratatui widget render PTY ตรง ๆ (`vt100::Parser` → ratatui Buffer). รองรับ alt-screen (example `long_running.rs` รัน `top`), resize, key/mouse/true-color. examples: `nested_shell`, `nested_shell_async`, `smux` → **ลองตัวนี้ก่อน**
- **`mprocs`** (Rust) — multiplexer หลาย process เป็น pane, ทำงาน vim/full-TUI ลูกได้ → reference architecture ใกล้สุด
- **`zellij`** (Rust) — multiplexer เต็มรูป: PTY + grid + alt-screen + resize + plugin. ขุมทรัพย์ source
- **`tuimux`** — embed btop/lazygit/Claude Code เป็น pane จริง (ยืนยัน nested TUI เวิร์ก)

stack ที่ล็อก: `tui-term` + `portable-pty` + `vt100` (fallback `wezterm-term`)
mitigation: alt-screen/redraw/mouse/resize ล้วนมีทางจัดการ (ส่ง SIGWINCH + pty resize แบบ zellij/mprocs)
**go-signal:** spike รัน Claude/Kimi ใน pane 80x24 → render ถูก + key ไป + resize ได้

## Tier 2 — Attach-out / Zoom fallback → ✅ GO (mature pattern)

zoom-to-fullscreen เป็น standard ใน zellij (`ToggleFocusFullscreen`) / tmux (attach/popup) / AI tools (Honeymux, Herdr) — keyboard-driven, persistent session, switch เร็ว
- ข้อเสีย: ไม่เห็น live ทุก pane พร้อมกัน → **product decision: live-all-panes = nice-to-have ไม่ใช่ must สำหรับ MVP**
- **Insight หลัก (แยก 2 ช่องทาง) — ลดเสี่ยง Tier 1+5 พร้อมกัน:**
  - **(ก) Control channel** = headless/structured (JSON/stream-json/ACP) → เชื่อถือ 100% สำหรับ logic/summarize/switch
  - **(ข) Watch channel** = PTY → ใช้เฉพาะ zoom/snapshot (ยอมเพี้ยนเล็กน้อยได้)
→ ดู ADR-001 (rendering model)

## Tier 3 — cross-OS process/cwd detection → ✅ GO

- **`sysinfo`** crate มี `Process::cwd()` ข้าม OS (Linux `/proc`, macOS `proc_pidinfo`/libproc, Win `NtQueryInformationProcess`), mature
- privilege: process ของ user เอง = ไม่ต้อง sudo (พอสำหรับ dev-process use case)
- fallback: `libproc` (macOS), `/proc` ตรง (Linux)
- perf: cache `System` instance, filter `ProcessesToUpdate::Some(&pids)` ถ้า process เยอะ
- **go-signal:** 20 บรรทัด list cwd ทุก process ของตัวเองบน macOS ได้ครบ

## Tier 4 — kill process tree → ✅ GO (robust)

- **`process-wrap`** (successor ของ `command-group`) — แนะนำสุด: Unix=process group (`setsid`+PGID), Windows=Job Object (kill tree อัตโนมัติ). kill ด้วย `.kill()` หรือ drop guard
- fallback: `kill_tree` (recursive via sysinfo), `nix` (`setsid`+`killpg`)
- best practice: graceful (SIGTERM) ก่อน รอ 3-5s แล้ว force kill tree; ใส่ Drop guard กัน panic ลืมฆ่า
- **go-signal:** spawn agent ที่ spawn uv→python→subprocess → ฆ่าหมด ไม่โดน process อื่น

## Tier 5 — cross-harness adapter (state detection) → ✅ GO (แรง)

ทุกตัวมี headless + structured → ไม่ต้อง scrape หน้าจอ:
| harness | structured mode |
|---|---|
| **Claude Code** (ดีสุด) | `--output-format stream-json` NDJSON + `--input-format stream-json` bidirectional + `-p` headless → รู้ tool calls / permission / complete / waiting |
| **Kimi** | **ACP** (Agent Client Protocol, JSON-RPC 2.0 streaming) — `kimi acp` เป็น server, สื่อสาร stdio สะอาดแบบ IDE-grade |
| **Grok** | `--output-format json` / streaming, `-p` headless, step-level events |
| **Codex** | `codex exec` non-interactive, approval `never` + JSONL |

architecture: `trait Harness { send_task / next_event / get_state }` + `enum AgentState { Running / WaitingInput / Finished / Error / Stuck }`
recommendation: ใช้ ACP เป็น unified protocol ถ้า agent รองรับ; Claude/Grok wrap ด้วย stream-json parser
**go-signal:** ส่ง task ที่ต้อง permission → detect "waiting input" ได้

## Tier 6 — ชื่อ → ❌ เปลี่ยน (Canopy ชนเต็ม ๆ)

- **Canopy ชน:** crates.io (`canopydb` ฯลฯ) + **GitHub project "Canopy" ของ Julien Simon = macOS app parallel Claude Code + git worktrees → ตรง use case มาก (market collision สูง)**
- Grove ชน (grove-rs + git-worktree+AI TUI Kanban), Foreman ชน, Conductor ชน
- **ว่าง/แนะนำ:** **Aviary** (ฝูงนก AI), **Thicket** (ดงของ worktree), **Warren** (rabbit warren = หลาย burrow)
- **go-signal:** ล็อกชื่อใหม่ก่อนจอง repo/crate

## Tier 7 — arch / Rosetta → ✅ GO

- spawn child ด้วย `arch -arm64`/`-x86_64` prefix (แก้ปัญหา tmux/Kimi ที่เจอใน demo)
- Canopy เองคอมไพล์ universal หรือ detect `std::env::consts::ARCH`; `portable-pty`/`process-wrap` รับ env prefix ได้
- **go-signal:** spawn arm64 child จาก x86_64 process ได้ชัวร์

## Tier 8 — competitive scan → ⚠️ GO แต่หนาแน่น

มีของคล้ายเยอะในปี 2026: **Grove**, Ralph TUI, Chloe, IttyBitty, TUICommander, renga, **maestro-tui**, abtop, **Canopy (Julien Simon)** — ส่วนใหญ่ = TUI/multiplexer + worktree + tmux/zellij wrapper + Kanban overview สำหรับ Claude/Grok/Kimi
- **ยังไม่มีใครรวมครบ:** daemonless + cwd-detection + auto kill-tree + structured-control + PTY watch/zoom hybrid + true cross-harness + bus + **ADHD control** + deep audit
- **ความเสี่ยงที่เหลือ = กลยุทธ์ ไม่ใช่เทคนิค:** ต้องดู Grove + Canopy(Julien) ให้ลึกก่อน เพื่อตัดสิน **build / fork / contribute** — ถ้าเขาทำ isolation+worktree+cross-harness แล้ว จุดต่างของเราจะเหลือ "ADHD lens + bus + audit" ซึ่งอาจเป็น fork/feature มากกว่า product ใหม่

---

## สรุปการตัดสินใจที่ล็อกได้แล้ว
1. **Tech stack:** Rust + ratatui + `tui-term` + `portable-pty` + `vt100` + `sysinfo` + `process-wrap`
2. **Rendering:** hybrid — control channel (headless/structured) + watch channel (PTY embed, zoom fallback) → ADR-001
3. **Daemonless:** ยืนยันทำได้ (sysinfo cwd-scan + flock + process-wrap)
4. **ต้องทำต่อ:** เปลี่ยนชื่อ + competitive deep-dive (build vs fork)
