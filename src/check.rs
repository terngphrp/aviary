//! The check gate: run the operator's check command in an agent's worktree
//! when it ends a turn, so "it says it's done" comes with an exit status.
//!
//! The cockpit runs the command itself, as code, rather than asking the agent
//! to. What a pass means is deliberately modest: the command exited 0. The
//! agent owns the files the command reads, so this is evidence, not proof.

use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    sync::{
        mpsc::{self, Receiver, Sender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// A check that runs longer than this is killed and reported as unrunnable.
pub const TIMEOUT: Duration = Duration::from_secs(120);
/// Checks allowed to run at once; the rest wait their turn. Cold builds are
/// CPU-heavy, and several at once make every pane sluggish.
pub const MAX_CONCURRENT: usize = 2;
/// How much of the output we keep for the operator to read.
const TAIL_LINES: usize = 40;
const TAIL_BYTES: usize = 4096;
const POLL: Duration = Duration::from_millis(50);
const KILL_GRACE: Duration = Duration::from_secs(2);

/// Shell exit codes meaning the command itself couldn't be started.
const EXIT_NOT_EXECUTABLE: i32 = 126;
const EXIT_NOT_FOUND: i32 = 127;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckStatus {
    /// No result for the work as it stands (never run, or the agent has
    /// started working again since).
    NotRun,
    Queued,
    Running,
    /// The command exited 0.
    Passed,
    /// The command ran and exited non-zero; holds the tail of its output.
    Failed(String),
    /// The check itself couldn't run or finish (missing command, timeout) —
    /// says nothing about the agent's work.
    Unrunnable(String),
}

impl CheckStatus {
    /// Worth interrupting the operator for: the work is known-bad, or we
    /// can't tell because the check is broken.
    pub fn is_alarm(&self) -> bool {
        matches!(self, CheckStatus::Failed(_) | CheckStatus::Unrunnable(_))
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, CheckStatus::Queued | CheckStatus::Running)
    }

    /// The captured output or reason, if there is one to show.
    pub fn detail(&self) -> Option<&str> {
        match self {
            CheckStatus::Failed(out) | CheckStatus::Unrunnable(out) => Some(out),
            _ => None,
        }
    }
}

/// A finished check, tagged so a result for work that has since changed can
/// be told apart and dropped.
#[derive(Debug)]
pub struct Finished {
    pub agent: usize,
    pub generation: u64,
    pub status: CheckStatus,
}

/// Handle to one running check. Dropping it kills the command's whole process
/// group, so cancelling, replacing or quitting never leaves a build behind.
pub struct Running {
    pgid: Arc<Mutex<Option<i32>>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let Some(pgid) = self.pgid.lock().ok().and_then(|mut p| p.take()) else {
            return;
        };
        kill_group(pgid, false);
        std::thread::spawn(move || {
            std::thread::sleep(KILL_GRACE);
            kill_group(pgid, true);
        });
    }
}

pub fn channel() -> (Sender<Finished>, Receiver<Finished>) {
    mpsc::channel()
}

/// Start `command` in `worktree` on its own thread; the outcome arrives on `done`.
pub fn start(
    agent: usize,
    generation: u64,
    command: &str,
    worktree: &Path,
    timeout: Duration,
    done: Sender<Finished>,
) -> Running {
    let pgid = Arc::new(Mutex::new(None));
    let shared = pgid.clone();
    let command = command.to_string();
    let worktree = worktree.to_path_buf();
    std::thread::spawn(move || {
        let status = run(&command, &worktree, timeout, &shared);
        let _ = done.send(Finished {
            agent,
            generation,
            status,
        });
    });
    Running { pgid }
}

fn run(command: &str, worktree: &Path, timeout: Duration, pgid: &Mutex<Option<i32>>) -> CheckStatus {
    let mut cmd = Command::new("sh");
    // One stream, in the order it was written, so the tail reads like a terminal.
    cmd.arg("-c")
        .arg(format!("exec 2>&1\n{command}"))
        .current_dir(worktree)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    own_process_group(&mut cmd);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => return CheckStatus::Unrunnable(format!("could not start: {e}")),
    };
    if let Ok(mut slot) = pgid.lock() {
        *slot = Some(child.id() as i32);
    }

    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut out);
        }
        out
    });

    let started = Instant::now();
    let exit = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() >= timeout => break None,
            Ok(None) => std::thread::sleep(POLL),
            Err(e) => return CheckStatus::Unrunnable(format!("lost track of the check: {e}")),
        }
    };

    // The group is gone (or about to be killed); nothing left for a later
    // cancel to signal, and the pid may be reused.
    let live = pgid.lock().ok().and_then(|mut slot| slot.take());
    if exit.is_none() {
        if let Some(group) = live {
            kill_group(group, true);
        }
        let _ = child.wait();
    }
    let output = reader.join().unwrap_or_default();
    classify(exit.map(|s| s.code()), &String::from_utf8_lossy(&output), timeout)
}

/// Turn how the command ended into a status. `exit` is `None` on timeout,
/// `Some(None)` when a signal ended it.
fn classify(exit: Option<Option<i32>>, output: &str, timeout: Duration) -> CheckStatus {
    match exit {
        None => CheckStatus::Unrunnable(format!("timed out after {}s", timeout.as_secs())),
        Some(Some(0)) => CheckStatus::Passed,
        Some(Some(code)) if code == EXIT_NOT_FOUND || code == EXIT_NOT_EXECUTABLE => {
            CheckStatus::Unrunnable(format!("check command could not run (exit {code})\n{}", tail(output)))
        }
        Some(Some(_)) => CheckStatus::Failed(tail(output)),
        Some(None) => CheckStatus::Unrunnable("check was killed by a signal".to_string()),
    }
}

/// The last lines of the output, made safe to draw: build tools colour their
/// output with escape sequences, which would otherwise scribble on the cockpit.
fn tail(output: &str) -> String {
    let clean = strip_control(output);
    let lines: Vec<&str> = clean.lines().collect();
    let kept = lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n");
    match kept.char_indices().nth_back(TAIL_BYTES.saturating_sub(1)) {
        Some((cut, _)) => kept[cut..].to_string(),
        None => kept,
    }
}

/// Drop ANSI escape sequences and other control bytes, keeping newlines and tabs.
pub fn strip_control(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // CSI: ESC [ params final-byte. Anything else: skip the next char.
            if chars.next_if_eq(&'[').is_some() {
                for f in chars.by_ref() {
                    if ('@'..='~').contains(&f) {
                        break;
                    }
                }
            } else {
                chars.next();
            }
        } else if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
        }
    }
    out
}

#[cfg(unix)]
fn own_process_group(cmd: &mut Command) {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
}

#[cfg(not(unix))]
fn own_process_group(_cmd: &mut Command) {}

#[cfg(unix)]
fn kill_group(pgid: i32, force: bool) {
    use nix::sys::signal::{killpg, Signal};
    use nix::unistd::Pid;
    if pgid > 1 {
        let signal = if force { Signal::SIGKILL } else { Signal::SIGTERM };
        // ESRCH when the group already exited — harmless.
        let _ = killpg(Pid::from_raw(pgid), signal);
    }
}

#[cfg(not(unix))]
fn kill_group(_pgid: i32, _force: bool) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_to_end(command: &str, timeout: Duration) -> CheckStatus {
        let (tx, rx) = channel();
        let _handle = start(7, 3, command, &std::env::temp_dir(), timeout, tx);
        let done = rx.recv_timeout(Duration::from_secs(20)).expect("check reports back");
        assert_eq!((done.agent, done.generation), (7, 3));
        done.status
    }

    #[test]
    fn exit_zero_passes() {
        assert_eq!(run_to_end("true", TIMEOUT), CheckStatus::Passed);
    }

    #[test]
    fn non_zero_exit_fails_with_the_output_from_both_streams() {
        let status = run_to_end("echo to-stdout; echo to-stderr >&2; exit 3", TIMEOUT);

        let CheckStatus::Failed(out) = status else {
            panic!("expected Failed, got {status:?}");
        };
        assert!(out.contains("to-stdout") && out.contains("to-stderr"), "{out}");
    }

    #[test]
    fn a_missing_command_is_unrunnable_not_a_failed_check() {
        let status = run_to_end("definitely-not-a-real-command-xyz", TIMEOUT);

        assert!(matches!(status, CheckStatus::Unrunnable(_)), "{status:?}");
    }

    #[test]
    fn a_check_that_outlives_the_timeout_is_killed_and_unrunnable() {
        let started = Instant::now();

        let status = run_to_end("sleep 30", Duration::from_millis(200));

        assert!(matches!(&status, CheckStatus::Unrunnable(why) if why.contains("timed out")));
        assert!(started.elapsed() < Duration::from_secs(10), "sleep was not killed");
    }

    #[cfg(unix)]
    #[test]
    fn dropping_the_handle_kills_the_command() {
        let marker = std::env::temp_dir().join(format!("aviary-check-cancel-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let (tx, _rx) = channel();
        let command = format!("sleep 1; touch '{}'", marker.display());

        let handle = start(0, 0, &command, &std::env::temp_dir(), TIMEOUT, tx);
        std::thread::sleep(Duration::from_millis(300)); // let it spawn
        drop(handle);
        std::thread::sleep(Duration::from_millis(1500));

        assert!(!marker.exists(), "cancelled check kept running");
    }

    #[test]
    fn tail_keeps_the_last_lines_and_strips_colour_codes() {
        let noisy: String = (1..=100).map(|i| format!("\u{1b}[31mline {i}\u{1b}[0m\n")).collect();

        let kept = tail(&noisy);

        assert!(kept.ends_with("line 100"));
        assert!(!kept.contains("line 60\n"), "kept more than {TAIL_LINES} lines");
        assert!(!kept.contains('\u{1b}'));
    }

    #[test]
    fn strip_control_removes_bytes_that_would_act_as_keystrokes() {
        assert_eq!(strip_control("a\u{3}b\rc\u{1b}]0;title\u{7}d"), "abc0;titled");
    }

    #[test]
    fn only_bad_or_broken_checks_are_alarms() {
        assert!(CheckStatus::Failed(String::new()).is_alarm());
        assert!(CheckStatus::Unrunnable(String::new()).is_alarm());
        for calm in [CheckStatus::NotRun, CheckStatus::Queued, CheckStatus::Running, CheckStatus::Passed] {
            assert!(!calm.is_alarm(), "{calm:?}");
        }
    }
}
