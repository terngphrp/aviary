# ADR-001: Two-channel rendering — structured control + PTY watch

**Status:** Accepted (2026-06-13, after risk research closed Tier 1/2/5).
**Superseded in part by [ADR-004](adr-004-state-via-hooks.md):** the control channel is
Claude lifecycle *hooks*, not headless `stream-json` — a single claude process can't be
both an interactive PTY and a headless emitter. The two-channel *intent* (trusted signal,
no screen-scraping) stands.

## Context
Agents (Claude/Kimi/Grok/Codex) เป็น full-screen TUI (alt-screen, true-color, mouse).
คำถามเดิม: จะ render หลาย agent ใน TUI เดียวยังไงให้ (ก) คุมได้แม่น (ข) คนดูสดได้ (ค) ไม่เปราะ

## Options
- **A. Scrape PTY screen** เพื่อรู้สถานะ agent → เปราะ (TUI chrome ปนข้อมูล)
- **B. Structured-only** (headless ล้วน) → แม่น แต่คนดู agent ทำงานสดไม่ได้
- **C. Two-channel hybrid** — แยก control ออกจาก watch

## Decision: C

แยกสองช่องทางต่อ agent:
- **Control channel = headless/structured** (`claude --output-format stream-json` / `kimi acp` / `grok --output-format json` / `codex exec`). Canopy ใช้ช่องนี้ตัดสินทุกอย่าง: state (Running/WaitingInput/Finished/Error/Stuck), routing, summarize, audit. **เชื่อถือ 100% ไม่ scrape**
- **Watch channel = PTY** (`tui-term` + `portable-pty` + `vt100`). สำหรับให้ "คนดู/คุยสด" เท่านั้น — ยอม render เพี้ยนเล็กน้อยได้

Display model:
- **Default = embed** (PTY pane ใน ratatui) เมื่อทำได้
- **Fallback = attach-out/zoom** — กด toggle fullscreen ยกจอให้ agent (zellij-style), Esc กลับ overview
- auto-fallback ถ้า embed เพี้ยน (วัดจาก vt100 parser error rate)

## Consequences
- ลดความเสี่ยง Tier 1 (embed) + Tier 5 (state detection) พร้อมกัน — ถ้า embed ห่วย logic ยังทำงานได้
- "live overlay ทุก pane พร้อมกัน" = nice-to-have ไม่ใช่ must (MVP zoom ทีละตัวได้)
- ต้องเขียน `trait Harness` ต่อ provider (ดู Tier 5) — adapter เป็นงานจริงแต่ตรงไปตรงมา
- audit/state มาจาก control channel → แม่นกว่าการอ่านจอ
