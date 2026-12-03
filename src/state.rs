//! Agent state — the basis of triage. Three different things used to share one
//! "idle" bucket; they're kept apart because they call for different responses:
//!   - Blocked: the agent stopped mid-work on a prompt only you can answer
//!   - Idle:    it finished its turn and is waiting for the next instruction
//!   - Quiet:   no output for a while and nothing told us why (a guess)
//!
//! Only some states are alarms. An alarm is something that stays broken until
//! you act (error, blocked). Idle and quiet mean an agent is free — worth
//! knowing, not worth shouting about, or eight agents ending a turn would
//! drown the one that is actually stuck.

use std::time::Duration;

/// How long an agent must be silent before it counts as Quiet.
pub const STALL: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentState {
    Running,
    Blocked,
    Idle,
    Quiet,
    Finished,
    /// Stopped on purpose; can be woken into the same conversation.
    Sleeping,
    Error,
}

impl AgentState {
    /// State from process facts alone (no self-report): exit status, else silence.
    pub fn derive(done: bool, exit_ok: Option<bool>, idle: Duration, threshold: Duration) -> Self {
        if done {
            match exit_ok {
                Some(false) => AgentState::Error,
                _ => AgentState::Finished,
            }
        } else if idle >= threshold {
            AgentState::Quiet
        } else {
            AgentState::Running
        }
    }

    /// Lower = more urgent. Known waits (blocked, idle) outrank the silence guess.
    pub fn rank(&self) -> u8 {
        match self {
            AgentState::Error => 0,
            AgentState::Blocked => 1,
            AgentState::Idle => 2,
            AgentState::Quiet => 3,
            AgentState::Finished => 4,
            AgentState::Sleeping => 5,
            AgentState::Running => 6,
        }
    }

    pub fn from_label(s: &str) -> Option<AgentState> {
        match s.trim().to_lowercase().as_str() {
            "running" => Some(AgentState::Running),
            "blocked" | "waiting" => Some(AgentState::Blocked),
            "idle" => Some(AgentState::Idle),
            "quiet" | "stalled" | "stuck" => Some(AgentState::Quiet),
            "done" | "finished" => Some(AgentState::Finished),
            "asleep" | "sleeping" => Some(AgentState::Sleeping),
            "error" | "failed" => Some(AgentState::Error),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            AgentState::Running => "running",
            AgentState::Blocked => "blocked",
            AgentState::Idle => "idle",
            AgentState::Quiet => "quiet",
            AgentState::Finished => "done",
            AgentState::Sleeping => "asleep",
            AgentState::Error => "error",
        }
    }

    /// Work has stopped and won't resume until you do something.
    pub fn is_alarm(&self) -> bool {
        matches!(self, AgentState::Error | AgentState::Blocked)
    }

    /// The agent is free for its next instruction (or looks like it).
    pub fn is_ready(&self) -> bool {
        matches!(self, AgentState::Idle | AgentState::Quiet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Duration = Duration::from_secs(45);

    #[test]
    fn derive_states() {
        use AgentState::*;
        // alive
        assert_eq!(AgentState::derive(false, None, Duration::ZERO, T), Running);
        assert_eq!(AgentState::derive(false, None, Duration::from_secs(60), T), Quiet);
        // exited
        assert_eq!(AgentState::derive(true, Some(true), Duration::ZERO, T), Finished);
        assert_eq!(AgentState::derive(true, Some(false), Duration::ZERO, T), Error);
        assert_eq!(AgentState::derive(true, None, Duration::ZERO, T), Finished); // not reaped yet
    }

    #[test]
    fn triage_rank_and_needs() {
        use AgentState::*;
        let urgent_first = [Error, Blocked, Idle, Quiet, Finished, Sleeping, Running];
        for pair in urgent_first.windows(2) {
            assert!(pair[0].rank() < pair[1].rank(), "{:?} should outrank {:?}", pair[0], pair[1]);
        }
        for s in [Error, Blocked] {
            assert!(s.is_alarm() && !s.is_ready(), "{s:?}");
        }
        for s in [Idle, Quiet] {
            assert!(s.is_ready() && !s.is_alarm(), "{s:?}");
        }
        for s in [Running, Finished, Sleeping] {
            assert!(!s.is_alarm() && !s.is_ready(), "{s:?} needs nothing from you");
        }
    }

    #[test]
    fn labels_keep_blocked_idle_and_quiet_apart() {
        use AgentState::*;
        assert_eq!(AgentState::from_label("blocked"), Some(Blocked));
        assert_eq!(AgentState::from_label("waiting"), Some(Blocked));
        assert_eq!(AgentState::from_label("idle"), Some(Idle));
        assert_eq!(AgentState::from_label("stalled"), Some(Quiet));
        for s in [Error, Blocked, Idle, Quiet, Finished, Sleeping, Running] {
            assert_eq!(AgentState::from_label(s.label()), Some(s), "label must round-trip");
        }
    }
}
