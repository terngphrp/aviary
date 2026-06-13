# Competitive Landscape — Aviary (2026-06-13)

> สรุปแบบไม่เข้าข้างตัวเอง: **base category อิ่มตัวแล้ว** — "parallel worktree agents" = table stakes
> **whitespace มีจริงแต่แคบ** = การ *รวม* 4 อย่างที่ยังไม่มีใครรวมในตัวเดียว terminal-native

---

## คู่แข่งที่ใกล้สุด (เรียงตามอันตราย)

| ตัว | คืออะไร | platform | harness | bus | ADHD UX | audit | ความอันตราย |
|---|---|---|---|---|---|---|---|
| **Grove** (GarrickZ2) | multi-agent IDE, agent graph คุยกัน | TS+Rust core, 5 surfaces | 10 ตัว (Kimi/OpenCode/Codex/Claude...) | **✓ (typed, DB-enforced — ดีกว่าที่เราวางแผน)** | ~ (Zen focus, status light) | ~ | 🔴🔴🔴 มี bus + cross-harness แล้ว |
| **agent-of-empires** (njbrake) | tmux-wrapper TUI+web | **Rust** | 9 ตัว | ✗ | ✗ | ~ | 🟠 ใกล้สุดเชิง architecture = fork candidate (60%) |
| **Claude Squad** (`cs`) | TUI + tmux + worktree | Go | cross | ✗ | ✗ | ✗ | 🟠 category king 7.8k★ = baseline ที่ต้องชนะ |
| **Conductor** (Melty) | parallel runner app | macOS GUI, closed | Claude+Codex | ✗ | **✓ "attention at a glance"** | ~ | 🟠 ใกล้สุดแกน ADHD/attention |
| **Canopy** (Julien Simon) | parallel Claude Code | macOS GUI (Swift), AGPL | **Claude-only** | ✗ | ~ | ~ | 🟡 ชื่อชน แต่ platform/harness ต่างชัด |
| **hcom** (aannoo) | comms layer (agent คุยกัน) | CLI/hook | cross | **✓ standalone** | ✗ | ~ | 🟡 เป็น bus เดี่ยว ๆ ไม่มีใคร integrate เข้า TUI |
| **Daintree** | cross-harness + cross-platform | — | cross | ? | ? | ? | 🟠 ต้อง follow-up scan (อันตรายเพราะ cross ทั้งคู่) |

อื่น ๆ ในสนาม (อิ่มตัว ~45 ตัวใน `awesome-agent-orchestrators` 715★): vibe-kanban (14.6k★ **กำลัง sunset**), emdash (2.4k★ YC), Crystal, dmux, uzi, amux, maestro, tuicommander (Rust+Tauri), ccswarm (Rust), Sculptor (Docker), ...

## Category buckets
1. tmux/zellij wrappers — **บ้านของ Aviary, แออัดสุด** (Claude Squad, dmux, uzi, amux, AoE)
2. Worktree+Kanban — vibe-kanban, forge, Ralph TUI
3. GUI/Desktop — Conductor, Crystal, emdash, mux
4. macOS-native — Conductor, Sculptor, Canopy(Julien), clave
5. Container isolation — Sculptor (Docker)
6. Cloud dispatch — Terragon/Backlog
7. Loop runners — Ralph variants
8. **Coordination bus เดี่ยว ๆ** — hcom, guild, swarm-protocol (ไม่มีใคร bundle เข้า orchestrator)

## Whitespace map (6 เสาของ Aviary ปะทะสนาม)

| เสา | ใครมีแล้ว | สถานะ |
|---|---|---|
| cross-harness | เพียบ | **commodity** ไม่ใช่ moat |
| worktree isolation | เกือบทุกตัว | **commodity** |
| terminal-native Rust binary | AoE, tuicommander, ccswarm | niche แต่ไม่ unique |
| **daemonless cwd-detect + auto-kill-tree** | **แทบไม่มีใคร** (ทุกตัวพึ่ง tmux/Docker/Electron เป็น daemon → orphan process) | 🟢 **whitespace จริง** |
| **fleet-bus ใน orchestrator** | hcom/guild เดี่ยว ๆ + **Grove (integrated แล้ว)** | 🟡 whitespace กำลังหด (Grove ชิงไป) |
| **ADHD-control UX (first-class)** | Conductor แค่ gesture | 🟢 **whitespace จริง** |
| **deep audit (terminal-native)** | cloud มี PR trail, TUI ส่วนใหญ่มีแค่ git diff | 🟢 mostly whitespace |

## Verdict (honest)

- **ชนะด้วย "parallel worktree agents" ไม่ได้** — DOA, ชนกำแพง 40+ ตัว
- **wedge ที่ป้องกันได้ = intersection ที่ยังไม่มีใครรวม:** (a) daemonless + kill-tree process hygiene + (b) integrated fleet-bus + (c) **ADHD supervision UX first-class** + (d) deep audit — ใน terminal-native Rust binary เดียว
- **Grove คืออันตรายที่สุด** — มี bus + cross-harness ดีกว่าที่เราวางแผน → ถ้า Grove เพิ่ม focus/triage mode + process lifecycle เมื่อไหร่ ช่องเราหดทันที → **stall detection + interruption queue ต้องเป็น MVP wedge ที่ออกก่อน**
- **build vs fork:**
  - ❌ อย่า fork Grove (TS-primary, 5-surface, ฝืน daemonless)
  - ❌ อย่า fork Claude Squad (Go, tmux-coupled)
  - 🟠 **agent-of-empires = fork candidate ที่ดีสุด** (Rust, cross-harness, worktree TUI+web, ~60%) — หรือใช้เป็น reference
  - ✅ build ใหม่ justify ได้ เพราะ daemonless/kill-tree + bus เป็น *architectural* ไม่ใช่ bolt-on
- **ความเสี่ยงหมวด:** vibe-kanban พุ่ง 14.6k★ แล้ว sunset → category ขึ้น-ลงเร็ว ต้องชัดว่าทำเพื่ออะไร (ใช้เอง? product?)

## Repositioning ที่แนะนำ
จาก ❌ "fleet ของ agent ที่คุยกัน" (commoditized — Grove ทำดีกว่า)
→ ✅ **"ห้องนักบินที่สงบสำหรับคนที่หลุดโฟกัส — ตัวเดียวที่เก็บกวาดให้เอง (daemonless/kill-tree) + audit ลึกสุด"**
นำด้วย ADHD(G) + process-hygiene(B/C) + audit(H); cross-harness/worktree = baseline เฉย ๆ

## Follow-up ที่ค้าง
- [ ] scan Daintree (cross-harness + cross-platform — อันตราย)
- [ ] ลองใช้ Grove + agent-of-empires จริง เพื่อรู้ว่าขาดอะไรจริง ๆ
