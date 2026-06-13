//! Heuristic agent state — the basis of triage. Precise WaitingInput/Stuck split
//! waits for the structured control channel (v0.4, ADR-001); for now "Idle" is the
//! "probably needs you" bucket derived from output silence.

use std::time::Duration;

/// How long an agent must be silent before it counts as Idle (stalled / maybe waiting).
pub const STALL: Duration = Duration::from_secs(45);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentState {
    Running,
    Idle,
    Finished,
    Error,
}

impl AgentState {
    pub fn derive(done: bool, exit_ok: Option<bool>, idle: Duration, threshold: Duration) -> Self {
        if done {
            match exit_ok {
                Some(false) => AgentState::Error,
                _ => AgentState::Finished,
            }
        } else if idle >= threshold {
            AgentState::Idle
        } else {
            AgentState::Running
        }
    }

    /// Lower = more urgent (triage order: Error > Idle > Finished > Running).
    pub fn rank(&self) -> u8 {
        match self {
            AgentState::Error => 0,
            AgentState::Idle => 1,
            AgentState::Finished => 2,
            AgentState::Running => 3,
        }
    }

    pub fn from_label(s: &str) -> Option<AgentState> {
        match s.trim().to_lowercase().as_str() {
            "running" => Some(AgentState::Running),
            "idle" | "blocked" | "waiting" => Some(AgentState::Idle),
            "done" | "finished" => Some(AgentState::Finished),
            "error" | "failed" => Some(AgentState::Error),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            AgentState::Running => "running",
            AgentState::Idle => "idle",
            AgentState::Finished => "done",
            AgentState::Error => "error",
        }
    }

    /// Tiered notification: only these "pop"; running stays calm.
    pub fn needs_you(&self) -> bool {
        matches!(self, AgentState::Error | AgentState::Idle)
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
        assert_eq!(AgentState::derive(false, None, Duration::from_secs(60), T), Idle);
        // exited
        assert_eq!(AgentState::derive(true, Some(true), Duration::ZERO, T), Finished);
        assert_eq!(AgentState::derive(true, Some(false), Duration::ZERO, T), Error);
        assert_eq!(AgentState::derive(true, None, Duration::ZERO, T), Finished); // not reaped yet
    }

    #[test]
    fn triage_rank_and_needs() {
        use AgentState::*;
        assert!(Error.rank() < Idle.rank());
        assert!(Idle.rank() < Finished.rank());
        assert!(Finished.rank() < Running.rank());
        assert!(Error.needs_you() && Idle.needs_you());
        assert!(!Running.needs_you() && !Finished.needs_you());
    }
}
