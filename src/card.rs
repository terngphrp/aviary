//! Wake cards: one small file per claude agent recording which conversation
//! it is in, so it can be put to sleep and woken — or picked up again after
//! the cockpit quits or crashes — without starting over.
//!
//! The card is kept up to date from the moment the agent reports its session,
//! not written at sleep time: a cockpit that dies has no chance to write one.
//! It holds ids only. Where and how to relaunch is recomputed from the agent's
//! name, so a tampered card can't redirect a wake somewhere else.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub name: String,
    /// Conversation to continue, as reported by the agent's SessionStart hook.
    pub session_id: Option<String>,
    /// Put to sleep on purpose (as opposed to merely checkpointed while live).
    pub asleep: bool,
}

/// Longest agent name we accept; it becomes a directory, a branch and a file name.
const MAX_NAME_LEN: usize = 40;
const MAX_SESSION_ID_LEN: usize = 64;

/// Agent names turn into `.aviary/worktrees/<name>`, branch `aviary/<name>`
/// and this card's file name, so anything that could climb out of those
/// (`..`, `/`, a leading `-` that reads as a flag) is refused.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_LEN
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A session id is passed to `claude --resume`; keep it to the shape of an id.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_SESSION_ID_LEN
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn dir(base: &Path) -> PathBuf {
    base.join(".aviary").join("sleep")
}

fn path(base: &Path, name: &str) -> Option<PathBuf> {
    valid_name(name).then(|| dir(base).join(format!("{name}.json")))
}

/// Write the card so a reader never sees half of it: temp file, then rename.
pub fn save(base: &Path, card: &Card) -> crate::Result<()> {
    let path = path(base, &card.name).ok_or_else(|| format!("bad agent name '{}'", card.name))?;
    std::fs::create_dir_all(dir(base))?;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(card)?)?;
    std::fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

/// The card for `name`, if there is a readable one with ids we'd trust.
pub fn load(base: &Path, name: &str) -> Option<Card> {
    let text = std::fs::read_to_string(path(base, name)?).ok()?;
    let card: Card = serde_json::from_str(&text).ok()?;
    let ids_ok = card.session_id.as_deref().is_none_or(valid_session_id);
    (card.name == name && ids_ok).then_some(card)
}

pub fn remove(base: &Path, name: &str) {
    if let Some(path) = path(base, name) {
        let _ = std::fs::remove_file(path);
    }
}

/// Is this agent asleep on purpose? `aviary clean` leaves such worktrees alone.
pub fn is_asleep(base: &Path, name: &str) -> bool {
    load(base, name).is_some_and(|card| card.asleep)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aviary-card-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn card(name: &str, asleep: bool) -> Card {
        Card {
            name: name.to_string(),
            session_id: Some("0f3a9c2e-1111-4222-8333-444455556666".to_string()),
            asleep,
        }
    }

    #[test]
    fn names_that_could_escape_their_directory_are_refused() {
        for bad in ["", "..", "../..", "a/b", "/abs", "-flag", "a b", "x".repeat(41).as_str()] {
            assert!(!valid_name(bad), "{bad:?} should be refused");
        }
        for good in ["alpha", "AGENT-03", "fix_auth-2"] {
            assert!(valid_name(good), "{good:?} should be accepted");
        }
    }

    #[test]
    fn save_then_load_round_trips() {
        let base = base("roundtrip");

        save(&base, &card("alpha", true)).unwrap();

        assert_eq!(load(&base, "alpha"), Some(card("alpha", true)));
        assert!(is_asleep(&base, "alpha"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_live_checkpoint_is_not_asleep() {
        let base = base("live");

        save(&base, &card("alpha", false)).unwrap();

        assert!(!is_asleep(&base, "alpha"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_card_with_a_suspicious_session_id_is_ignored() {
        let base = base("tampered");
        std::fs::create_dir_all(dir(&base)).unwrap();
        let tampered = r#"{"name":"alpha","session_id":"x; rm -rf ~","asleep":true}"#;
        std::fs::write(dir(&base).join("alpha.json"), tampered).unwrap();

        assert_eq!(load(&base, "alpha"), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_card_claiming_another_agents_name_is_ignored() {
        let base = base("renamed");
        save(&base, &card("beta", true)).unwrap();
        std::fs::rename(dir(&base).join("beta.json"), dir(&base).join("alpha.json")).unwrap();

        assert_eq!(load(&base, "alpha"), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn save_refuses_a_traversing_name_and_remove_is_quiet_when_absent() {
        let base = base("refuse");

        assert!(save(&base, &card("../escape", true)).is_err());
        remove(&base, "never-existed");
        let _ = std::fs::remove_dir_all(&base);
    }
}
