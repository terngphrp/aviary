//! `aviary.toml` — the only config v0 needs: a list of agents to run.

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub agents: Vec<AgentConfig>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AgentConfig {
    /// Display name + worktree/branch slug.
    pub name: String,
    /// Which harness binary to launch: claude | kimi | grok | shell.
    pub harness: String,
    /// Optional task/prompt to hand the agent on launch.
    #[serde(default)]
    pub task: Option<String>,
    /// Path to the git repo we cut an isolated worktree from.
    pub repo: String,
}

impl Config {
    pub fn load(path: &Path) -> crate::Result<Config> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        let cfg: Config = toml::from_str(&text)
            .map_err(|e| format!("parse {}: {e}", path.display()))?;
        if cfg.agents.is_empty() {
            return Err("config has no [[agents]]".into());
        }
        // Names must be unique — they become worktree dirs and branch names.
        let mut seen = std::collections::HashSet::new();
        for a in &cfg.agents {
            if !seen.insert(&a.name) {
                return Err(format!("duplicate agent name: {}", a.name).into());
            }
        }
        Ok(cfg)
    }
}
