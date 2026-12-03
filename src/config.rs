//! `aviary.toml` — fleets of agents, each agent in its own git worktree.
//!
//! Two shapes are accepted on load:
//!   - grouped:   [[fleets]] with name/description + nested [[fleets.agents]]
//!   - flat (legacy): top-level [[agents]] — wrapped into a single "default" fleet
//!
//! Save always writes the grouped [[fleets]] shape, so a load->save->load round
//! trip yields equal data (legacy flat configs come back as the "default" fleet).

use std::path::Path;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct AgentConfig {
    /// Display name + worktree/branch slug (unique across all fleets).
    pub name: String,
    /// Harness binary to launch: claude | kimi | grok | shell.
    pub harness: String,
    /// What this agent is for — shown in the sidebar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Optional task/prompt handed to the agent on launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Path to the git repo we cut an isolated worktree from.
    pub repo: String,
    /// Shell command the cockpit runs in this agent's worktree when it ends a
    /// turn (overrides the top-level `check`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct FleetConfig {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<AgentConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct RawConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    check: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    agents: Vec<AgentConfig>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    fleets: Vec<FleetConfig>,
}

/// Normalized config: always a list of fleets.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub fleets: Vec<FleetConfig>,
    /// Check command for every agent that doesn't set its own — including
    /// agents added later over the bus, which can't bring a command with them.
    pub check: Option<String>,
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

        Ok(Config { fleets, check: raw.check })
    }

    /// Just the top-level `check` from a config file, for launches that build
    /// their fleet some other way (`aviary plan`) but should still be checked.
    pub fn default_check(path: &Path) -> Option<String> {
        let text = std::fs::read_to_string(path).ok()?;
        toml::from_str::<RawConfig>(&text).ok()?.check
    }

    /// Serialize the current fleet layout back to `path` as `aviary.toml`.
    ///
    /// Writes only the grouped `[[fleets]]` shape (never legacy top-level
    /// `[[agents]]`), so reloading reproduces exactly this `Config`.
    pub fn save(&self, path: &Path) -> crate::Result<()> {
        let raw = RawConfig {
            check: self.check.clone(),
            agents: Vec::new(),
            fleets: self.fleets.clone(),
        };
        let text =
            toml::to_string_pretty(&raw).map_err(|e| format!("serialize config: {e}"))?;
        std::fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
        Ok(())
    }

    /// Persist a runtime fleet/grouping layout to `path`.
    ///
    /// The app layer maps its live `Fleet` + `AgentRuntime` set into
    /// `FleetConfig`/`AgentConfig` values and calls this on exit so that the
    /// in-memory grouping (the `n` key, `aviary plan` fleets) survives a restart.
    pub fn persist(path: &Path, fleets: Vec<FleetConfig>) -> crate::Result<()> {
        Config { fleets, check: None }.save(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    fn tmp(name: &str) -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "aviary_cfg_test_{}_{}_{}.toml",
            std::process::id(),
            name,
            n
        ))
    }

    #[test]
    fn round_trip_grouped() {
        let path = tmp("grouped");
        let text = r#"
[[fleets]]
name = "alpha"
description = "first fleet"

[[fleets.agents]]
name = "a1"
harness = "claude"
repo = "/tmp/repo"
task = "do the thing"

[[fleets.agents]]
name = "a2"
harness = "shell"
repo = "/tmp/repo"

[[fleets]]
name = "beta"

[[fleets.agents]]
name = "b1"
harness = "grok"
description = "beta agent"
repo = "/tmp/repo2"
"#;
        std::fs::write(&path, text).unwrap();

        let c1 = Config::load(&path).unwrap();
        c1.save(&path).unwrap();
        let c2 = Config::load(&path).unwrap();

        assert_eq!(c1, c2, "load->save->load must round-trip equal");
        assert_eq!(c1.fleets.len(), 2);
        assert_eq!(c1.fleets[0].name, "alpha");
        assert_eq!(c1.fleets[0].agents[0].task.as_deref(), Some("do the thing"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn round_trip_legacy_flat() {
        let path = tmp("flat");
        let text = r#"
[[agents]]
name = "solo"
harness = "claude"
repo = "/tmp/repo"
"#;
        std::fs::write(&path, text).unwrap();

        let c1 = Config::load(&path).unwrap();
        // Legacy flat agents are folded into a "default" fleet.
        assert_eq!(c1.fleets[0].name, "default");

        c1.save(&path).unwrap();
        let c2 = Config::load(&path).unwrap();

        assert_eq!(c1, c2, "legacy flat config must round-trip via the default fleet");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn persist_runtime_grouping() {
        let path = tmp("persist");
        let fleets = vec![FleetConfig {
            name: "regrouped".into(),
            description: Some("created at runtime via the n key".into()),
            agents: vec![
                AgentConfig {
                    name: "x".into(),
                    harness: "claude".into(),
                    description: None,
                    task: None,
                    repo: "/tmp/r".into(),
                    check: None,
                },
                AgentConfig {
                    name: "y".into(),
                    harness: "shell".into(),
                    description: Some("helper".into()),
                    task: Some("watch logs".into()),
                    repo: "/tmp/r".into(),
                    check: Some("make test".into()),
                },
            ],
        }];

        Config::persist(&path, fleets.clone()).unwrap();
        let loaded = Config::load(&path).unwrap();

        assert_eq!(loaded.fleets, fleets, "persisted runtime grouping must reload identically");
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn top_level_and_per_agent_check_round_trip() {
        let path = tmp("check");
        let text = r#"
check = "cargo check"

[[fleets]]
name = "alpha"

[[fleets.agents]]
name = "a1"
harness = "claude"
repo = "/tmp/repo"
check = "cargo test"

[[fleets.agents]]
name = "a2"
harness = "claude"
repo = "/tmp/repo"
"#;
        std::fs::write(&path, text).unwrap();

        let c1 = Config::load(&path).unwrap();
        c1.save(&path).unwrap();
        let c2 = Config::load(&path).unwrap();

        assert_eq!(c1, c2);
        assert_eq!(c2.check.as_deref(), Some("cargo check"));
        assert_eq!(c2.fleets[0].agents[0].check.as_deref(), Some("cargo test"));
        assert_eq!(c2.fleets[0].agents[1].check, None);
        std::fs::remove_file(&path).ok();
    }
}
