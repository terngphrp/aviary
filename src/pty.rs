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

        let parser = Arc::new(RwLock::new(vt100::Parser::new(rows, cols, 0)));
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

    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        // Hygiene guard: never orphan the child, even on panic/early return.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
