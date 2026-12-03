//! Aviary — personal-use TUI that supervises a fleet of AI coding agents in
//! isolated git worktrees. v0.1 = walking skeleton (multiplex + switch/zoom).

pub mod app;
pub mod card;
pub mod changelog;
pub mod check;
pub mod clean;
pub mod config;
pub mod control;
pub mod grid;
pub mod guard;
pub mod harness;
pub mod harvest;
pub mod keys;
pub mod planner;
pub mod pty;
pub mod registry;
pub mod state;
pub mod statusline;
pub mod ui;
pub mod worktree;

/// Crate-wide boxed error — keeps the skeleton dependency-light (no anyhow yet).
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
