//! `aviary.toml` — fleets of agents, each agent in its own git worktree.
//!
//! Two shapes are accepted:
//!   - grouped:   [[fleets]] with name/description + nested [[fleets.agents]]
//!   - flat (legacy): top-level [[agents]] — wrapped into a single "default" fleet

use std::path::Path;

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct AgentConfig {
    /// Display name + worktree/branch slug (unique across all fleets).
    pub name: String,
    /// Harness binary to launch: claude | kimi | grok | shell.
    pub harness: String,
    /// What this agent is for — shown in the sidebar.
    #[serde(default)]
    pub description: Option<String>,
    /// Optional task/prompt handed to the agent on launch.
    #[serde(default)]
    pub task: Option<String>,
    /// Path to the git repo we cut an isolated worktree from.
    pub repo: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FleetConfig {
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub agents: Vec<AgentConfig>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawConfig {
    #[serde(default)]
    agents: Vec<AgentConfig>,
    #[serde(default)]
    fleets: Vec<FleetConfig>,
}

/// Normalized config: always a list of fleets.
#[derive(Debug, Clone)]
pub struct Config {
    pub fleets: Vec<FleetConfig>,
}

impl Config {
    pub fn load(path: &Path) -> crate::Result<Config> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        let raw: RawConfig =
            toml::from_str(&text).map_err(|e| format!("parse {}: {e}", path.display()))?;

        let mut fleets = raw.fleets;
        // Fold any legacy top-level agents into a default fleet.
        if !raw.agents.is_empty() {
            fleets.insert(
                0,
                FleetConfig {
                    name: "default".to_string(),
                    description: None,
                    agents: raw.agents,
                },
            );
        }

        if fleets.iter().all(|f| f.agents.is_empty()) {
            return Err("config has no agents (add [[fleets]] + [[fleets.agents]] or [[agents]])".into());
        }

        // Agent names become worktree dirs + branch names — must be globally unique.
        let mut seen = std::collections::HashSet::new();
        for f in &fleets {
            for a in &f.agents {
                if !seen.insert(a.name.clone()) {
                    return Err(format!("duplicate agent name: {}", a.name).into());
                }
            }
        }
        // Fleet names must be unique too.
        let mut fseen = std::collections::HashSet::new();
        for f in &fleets {
            if !fseen.insert(f.name.clone()) {
                return Err(format!("duplicate fleet name: {}", f.name).into());
            }
        }

        Ok(Config { fleets })
    }
}
