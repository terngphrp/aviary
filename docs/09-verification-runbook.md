# Verification Runbook — built features, real TTY

> ฟีเจอร์ทุกตัวถึง v0.2+ build/clippy/test ผ่าน แต่**ยังไม่เคยเห็นรันบน TTY จริง**
> ส่วน headless ตรวจได้ (ทำแล้ว ด้านล่าง) ส่วน visual คุณต้องรันเองในเทอร์มินัลจริง (Ghostty/iTerm2/Apple Terminal)
> ติ๊ก [x] เมื่อผ่าน, จดอาการถ้าเจอบั๊ก → ป้อนเข้า diagnose

## A. Headless — ตรวจแล้วใน session 2026-06-13 (ไม่ต้องทำซ้ำ)
- [x] `aviary --dry-run 3` → launch 4 agents / 2 fleets เข้า worktree, Drop-kill, exit 0
- [x] shell harness ไม่มี orphan process หลังปิด (Drop kill ตรงๆ พอ)
- [x] **พบ: worktree leak** — `.aviary/worktrees/{alpha,beta,gamma,delta}` ค้างหลังปิด (Drop ฆ่า process แต่ไม่ลบ worktree) → ยืนยัน need `aviary clean` (v0.3)
- [x] **พบ: stale branch cruft** — `aviary/{agent01-08,ui-*,api-*,w1,w2}` ค้างจาก session เก่า (0 commits ahead) → `aviary clean` ควรเก็บ (ลบหมดแล้ว 2026-06-13)
- [x] **kill-tree process-group kill** — fixture: agent harness = script ที่ `sleep 600 &` (grandchild) แล้ว block; `aviary --dry-run 4` → หลัง Drop/terminate_tree ทั้ง child + grandchild ตาย (`killpg` ยิง pgid==childpid). พิสูจน์ orphan-risk แก้แล้ว โดยไม่ต้อง TTY
- [x] **aviary clean orphan-kill (PID registry)** — verified ของจริง: spawn fleet → registry จด 4 pid → `aviary clean` ลบ 4 worktree+branch สำเร็จ ขณะที่ MCP servers (oracle-v2 5841, chroma 7256) **รอด** (ไม่อยู่ใน registry → `[skip] NOT aviary-spawned`). lsof ยืนยันว่า MCP cwd อยู่ใน worktree จริง → ฉะนั้น cwd-guess เดิมไม่ปลอดภัย, ต้องใช้ registry (`src/registry.rs`)

## B. Visual — ต้องรันเองบน TTY จริง

### B1. Walking skeleton (v0.1)
```
aviary            # ใช้ aviary.toml (4 shell agents)
```
- [ ] render ไม่เพี้ยน (ขอบ, สี, ตัวอักษร) ใน Ghostty / iTerm2 / Apple Terminal
- [ ] Tab / ↑↓ สลับ agent ได้
- [ ] Enter หรือ z = zoom เข้า agent ที่ focus, Ctrl+B = unzoom
- [ ] พิมพ์ใส่ agent ที่ focus แล้ว key ไปถึง (เช่น `ls<Enter>` ใน shell)
- [ ] resize เทอร์มินัล แล้ว layout ปรับตาม ไม่ค้าง
- [ ] **Ctrl+Q เท่านั้น = quit** (q เฉยๆ ต้องพิมพ์เข้า agent ได้ ไม่ออกโปรแกรม)

### B2. Triage banner (v0.2 wedge) — `state::STALL` 45s
- [ ] เปิด aviary, ปล่อย agent นิ่ง ~45 วินาที (ไม่มี output ใหม่)
- [ ] banner `⚠ N need you` โผล่ขึ้น
- [ ] agent ที่ stall ขึ้นอันดับบนสุดของ triage list (waiting > stuck > done > running)

### B3. Change log (v0.2 wedge) — key `c`
- [ ] focus agent ที่แก้ไฟล์ในworktree (เช่น สั่ง shell ตัวนึง `echo hi > x.txt`)
- [ ] กด `c` → diff panel โผล่ โชว์ `git diff main...<branch>` (ไฟล์ + diffstat)
- [ ] กด `c` อีกครั้ง / Esc → ปิด panel

### B4. Adaptive grid (v0.2+) — key `g`
- [ ] กด `g` → เข้า modal grid mode
- [ ] 4 agents = 2×2 tile
- [ ] **spatial nav**: อยู่ล่างซ้าย กด↑ → ไปบนซ้าย (ไม่ใช่บนขวา); ล่างขวา กด↑ → บนขวา
- [ ] caveat: pane < ~80 cols claude/grok (Ink TUI) อาจเพี้ยน — ยังไม่มี guard, จดถ้าเจอ

### B5. Multi-select broadcast — key `n` / `b`
- [ ] `n` = grouping/select หลาย agent
- [ ] `b` = broadcast พิมพ์ครั้งเดียวส่งเข้าทุก agent ที่เลือก

### B6. `aviary plan` กับ claude จริง
```
aviary plan "build a todo CLI: parser, storage, tests" --dry-plan   # ดู JSON ก่อน ไม่ launch
aviary plan "build a todo CLI: parser, storage, tests"              # launch จริง
```
- [ ] `--dry-plan`: claude คืน JSON ที่ parse ได้ (ไม่ใช่ prose/markdown ปน)
- [ ] launch จริง: panes เปิดตาม task, tile grid ถูก, แต่ละ pane มี desc ว่าทำอะไร
- [ ] ถ้า claude คืน JSON ห่อ markdown fence — จดว่า parser รับมือได้/ไม่ได้

### B7. `aviary ctl` live-apply (2 เทอร์มินัล)
เทอร์มินัล 1: `aviary` (cockpit รันค้าง)
เทอร์มินัล 2:
```
aviary ctl spawn --name x --harness shell --desc "live add"
aviary ctl send --to x --text "echo hello"
aviary ctl note --name x --desc "renamed live"
aviary ctl kill --name x
```
- [ ] spawn → pane ใหม่โผล่ใน cockpit ที่รันอยู่ (live)
- [ ] send → ข้อความเข้า agent x
- [ ] note → desc เปลี่ยนใน UI
- [ ] kill → pane หาย

## C. หลังทดสอบทุกครั้ง — cleanup
```
git worktree remove --force .aviary/worktrees/* 2>/dev/null
git worktree prune
rm -rf .aviary
ps aux | grep aviary/worktrees | grep -v grep    # ต้องว่าง
```
ลบ test branches ที่เหลือ (ตรวจ `git rev-list --count master..<branch>` = 0 ก่อน):
```
git branch | grep '^  aviary/' | xargs -r git branch -D
```
