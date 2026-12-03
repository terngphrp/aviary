//! A single agent running in a PTY, captured into a vt100 parser.

use std::{
    io::{Read, Write},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, RwLock,
    },
    time::{Duration, Instant},
};

use bytes::Bytes;
use portable_pty::{Child, CommandBuilder, MasterPty, NativePtySystem, PtySize, PtySystem};

/// How long we let the process group wind down after SIGTERM before SIGKILL.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(4);
/// Rows of history each pane keeps for scrolling back (≈32 bytes per cell,
/// so about 13 MB for a full 200-column pane).
const SCROLLBACK_ROWS: usize = 2000;
/// How often we poll for child exit while waiting out the grace period.
const SHUTDOWN_POLL: Duration = Duration::from_millis(100);

/// Result of a graceful shutdown attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ShutdownOutcome {
    /// Process exited on its own (already gone, or after SIGTERM).
    ExitedGracefully,
    /// Process had to be SIGKILLed after the grace period elapsed.
    Killed,
}

/// Pure SIGTERM-wait-then-SIGKILL sequencing, with the clock, sleeping, and
/// signal/exit effects injected so it can be unit-tested without real
/// processes. Returns whether the process left gracefully or had to be killed.
fn run_shutdown_sequence(
    grace: Duration,
    poll: Duration,
    mut send_term: impl FnMut(),
    mut has_exited: impl FnMut() -> bool,
    mut send_kill: impl FnMut(),
    mut sleep: impl FnMut(Duration),
    mut elapsed: impl FnMut() -> Duration,
) -> ShutdownOutcome {
    // Already gone — don't bother signalling a group that may have been reused.
    if has_exited() {
        return ShutdownOutcome::ExitedGracefully;
    }

    send_term();

    while elapsed() < grace {
        if has_exited() {
            return ShutdownOutcome::ExitedGracefully;
        }
        sleep(poll);
    }

    // One last check so a process that exited right on the deadline isn't killed.
    if has_exited() {
        return ShutdownOutcome::ExitedGracefully;
    }

    send_kill();
    ShutdownOutcome::Killed
}

pub struct PtySession {
    parser: Arc<RwLock<vt100::Parser>>,
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    tx: mpsc::Sender<Bytes>,
    child_done: Arc<AtomicBool>,
    /// Last time the agent produced output (for stall detection).
    last_activity: Arc<Mutex<Instant>>,
    /// Exit success, recorded once the child is reaped (None until then).
    exit_recorded: Option<bool>,
    /// Child pid, recorded for the v0.3 kill-tree work.
    pid: Option<u32>,
}

impl PtySession {
    pub fn spawn(cmd: CommandBuilder, cols: u16, rows: u16) -> crate::Result<Self> {
        let pty_system = NativePtySystem::default();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("openpty: {e}"))?;

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("spawn: {e}"))?;
        let pid = child.process_id();
        drop(pair.slave); // close slave in parent so EOF propagates on child exit

        let master = pair.master;
        let mut reader = master
            .try_clone_reader()
            .map_err(|e| format!("clone reader: {e}"))?;
        let mut writer = master
            .take_writer()
            .map_err(|e| format!("take writer: {e}"))?;

        let parser = Arc::new(RwLock::new(vt100::Parser::new(rows, cols, SCROLLBACK_ROWS)));
        let child_done = Arc::new(AtomicBool::new(false));
        let last_activity = Arc::new(Mutex::new(Instant::now()));

        {
            let parser = parser.clone();
            let child_done = child_done.clone();
            let last_activity = last_activity.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if let Ok(mut t) = last_activity.lock() {
                                *t = Instant::now();
                            }
                            if let Ok(mut p) = parser.write() {
                                p.process(&buf[..n]);
                            }
                        }
                    }
                }
                child_done.store(true, Ordering::SeqCst);
            });
        }

        let (tx, rx) = mpsc::channel::<Bytes>();
        std::thread::spawn(move || {
            while let Ok(bytes) = rx.recv() {
                if writer.write_all(&bytes).is_err() || writer.flush().is_err() {
                    break;
                }
            }
        });

        Ok(Self {
            parser,
            master,
            child,
            tx,
            child_done,
            last_activity,
            exit_recorded: None,
            pid,
        })
    }

    /// Time since the agent last produced output.
    pub fn idle_for(&self) -> Duration {
        self.last_activity
            .lock()
            .map(|t| t.elapsed())
            .unwrap_or_default()
    }

    /// Reap the child once it's done so we can report success/failure. Cheap to
    /// call every frame — it records the exit code at most once.
    pub fn poll_exit(&mut self) {
        if self.exit_recorded.is_none() && self.is_done() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit_recorded = Some(status.success());
            }
        }
    }

    pub fn exit_ok(&self) -> Option<bool> {
        self.exit_recorded
    }

    pub fn send(&self, bytes: Vec<u8>) {
        let _ = self.tx.send(Bytes::from(bytes));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        if let Ok(mut p) = self.parser.write() {
            p.screen_mut().set_size(rows, cols);
        }
    }

    /// Scroll the view by `rows` (positive = back into history). Clamped by
    /// the parser to what history exists; full-screen programs keep none.
    pub fn scroll_by(&self, rows: isize) {
        if let Ok(mut p) = self.parser.write() {
            let now = p.screen().scrollback();
            p.screen_mut().set_scrollback(now.saturating_add_signed(rows));
        }
    }

    /// Rows the view is scrolled back from live output (0 = live).
    pub fn scrolled_back(&self) -> usize {
        self.parser.read().map(|p| p.screen().scrollback()).unwrap_or(0)
    }

    pub fn scroll_to_live(&self) {
        if let Ok(mut p) = self.parser.write() {
            p.screen_mut().set_scrollback(0);
        }
    }

    pub fn is_done(&self) -> bool {
        self.child_done.load(Ordering::SeqCst)
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// Run `f` with read access to the current vt100 screen.
    pub fn with_screen<R>(&self, f: impl FnOnce(&vt100::Screen) -> R) -> R {
        let parser = self.parser.read().unwrap();
        f(parser.screen())
    }

    /// Non-blocking kill for the live path (e.g. `ctl kill` applied on the TUI
    /// event-loop thread): SIGTERM the group now, then escalate to SIGKILL after
    /// the grace period on a detached thread so the UI never freezes. The child
    /// is reaped by `Drop`'s `terminate_tree` backstop when the app exits.
    #[cfg(unix)]
    pub fn kill_nonblocking(&self) {
        use nix::sys::signal::{killpg, Signal};
        use nix::unistd::Pid;

        let Some(pid) = self.pid.filter(|&p| p > 1) else {
            return;
        };
        let raw = pid as i32;
        let _ = killpg(Pid::from_raw(raw), Signal::SIGTERM);
        let grace = SHUTDOWN_GRACE;
        std::thread::spawn(move || {
            std::thread::sleep(grace);
            // ESRCH if the group already exited — harmless.
            let _ = killpg(Pid::from_raw(raw), Signal::SIGKILL);
        });
    }

    #[cfg(not(unix))]
    pub fn kill_nonblocking(&self) {
        // No portable group-signal; Drop's terminate_tree handles teardown.
    }

    /// Gracefully tear down the whole process tree the agent spawned.
    ///
    /// portable-pty puts the child in its own session (setsid in pre_exec), so
    /// the child is the leader of a process group whose pgid == child pid. Any
    /// subprocess claude/grok forks inherits that group, so signalling the group
    /// (not just the direct child) is what stops orphans from leaking. We send
    /// SIGTERM to the group, give it a few seconds to wind down, then SIGKILL
    /// anything still alive. The raw child kill/wait at the end is the backstop
    /// for the non-unix path and for a missing pid.
    #[cfg(unix)]
    fn terminate_tree(&mut self) {
        use nix::sys::signal::{killpg, Signal};
        use nix::unistd::Pid;

        if let Some(pid) = self.pid {
            // pid 0/1 would be "current/init group" — never signal those.
            if pid > 1 {
                let pgid = Pid::from_raw(pid as i32);
                let start = Instant::now();
                run_shutdown_sequence(
                    SHUTDOWN_GRACE,
                    SHUTDOWN_POLL,
                    || {
                        let _ = killpg(pgid, Signal::SIGTERM);
                    },
                    || matches!(self.child.try_wait(), Ok(Some(_))),
                    || {
                        let _ = killpg(pgid, Signal::SIGKILL);
                    },
                    std::thread::sleep,
                    || start.elapsed(),
                );
            }
        }

        // Backstop: never orphan the direct child, even if pid was missing.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    #[cfg(not(unix))]
    fn terminate_tree(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        // Hygiene guard: never orphan the tree, even on panic/early return.
        self.terminate_tree();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Drives `run_shutdown_sequence` with a virtual clock: `sleep` advances
    /// time, `elapsed` reads it, and the process is considered exited once the
    /// virtual clock passes `exit_at` (None = never exits).
    struct Harness {
        now: Cell<Duration>,
        exit_at: Option<Duration>,
        term_calls: Cell<u32>,
        kill_calls: Cell<u32>,
    }

    impl Harness {
        fn new(exit_at: Option<Duration>) -> Self {
            Self {
                now: Cell::new(Duration::ZERO),
                exit_at,
                term_calls: Cell::new(0),
                kill_calls: Cell::new(0),
            }
        }

        fn run(&self) -> ShutdownOutcome {
            run_shutdown_sequence(
                SHUTDOWN_GRACE,
                SHUTDOWN_POLL,
                || self.term_calls.set(self.term_calls.get() + 1),
                || self.exit_at.is_some_and(|t| self.now.get() >= t),
                || self.kill_calls.set(self.kill_calls.get() + 1),
                |d| self.now.set(self.now.get() + d),
                || self.now.get(),
            )
        }
    }

    #[test]
    fn already_exited_sends_no_signals() {
        let h = Harness::new(Some(Duration::ZERO));
        assert_eq!(h.run(), ShutdownOutcome::ExitedGracefully);
        assert_eq!(h.term_calls.get(), 0);
        assert_eq!(h.kill_calls.get(), 0);
    }

    #[test]
    fn exits_after_sigterm_within_grace() {
        // Exits half a second in — well inside the grace window.
        let h = Harness::new(Some(Duration::from_millis(500)));
        assert_eq!(h.run(), ShutdownOutcome::ExitedGracefully);
        assert_eq!(h.term_calls.get(), 1, "SIGTERM should be sent once");
        assert_eq!(h.kill_calls.get(), 0, "SIGKILL must not be sent");
    }

    #[test]
    fn escalates_to_sigkill_when_never_exits() {
        let h = Harness::new(None);
        assert_eq!(h.run(), ShutdownOutcome::Killed);
        assert_eq!(h.term_calls.get(), 1, "SIGTERM should be sent once");
        assert_eq!(h.kill_calls.get(), 1, "SIGKILL should be sent once");
        assert!(
            h.now.get() >= SHUTDOWN_GRACE,
            "should wait out the full grace period before killing"
        );
    }

    #[test]
    fn exit_exactly_on_deadline_is_graceful() {
        // Process exits right at the grace boundary; the post-loop check catches it.
        let h = Harness::new(Some(SHUTDOWN_GRACE));
        assert_eq!(h.run(), ShutdownOutcome::ExitedGracefully);
        assert_eq!(h.kill_calls.get(), 0);
    }
}
