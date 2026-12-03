//! `aviary statusline` — sits in a claude agent's status line slot to pick up
//! claude's own running cost, then hands over to the operator's usual status
//! line so the pane looks the way they set it up.
//!
//! The figure is claude's estimate at API prices. On a subscription it is not
//! what was charged; it's shown as an approximation for comparing agents.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde_json::Value;

/// Smallest change worth putting on the bus. The status line refreshes many
/// times a minute; without this the bus file would fill with repeats.
const MIN_REPORTED_CHANGE_USD: f64 = 0.01;

/// The cost claude reports for the conversation in this payload.
pub fn reported_cost(payload: &Value) -> Option<(String, f64)> {
    let session = payload["session_id"].as_str()?;
    let usd = payload["cost"]["total_cost_usd"].as_f64()?;
    (crate::card::valid_session_id(session) && usd.is_finite() && usd >= 0.0)
        .then(|| (session.to_string(), usd))
}

/// Has the figure moved enough since we last sent it? A new conversation
/// always counts, since its total starts again from zero.
pub fn worth_reporting(last: Option<&(String, f64)>, session: &str, usd: f64) -> bool {
    match last {
        Some((last_session, last_usd)) if last_session == session => {
            usd - last_usd >= MIN_REPORTED_CHANGE_USD
        }
        _ => true,
    }
}

fn last_path(base: &Path, name: &str) -> PathBuf {
    base.join(".aviary").join("cost").join(name)
}

fn read_last(base: &Path, name: &str) -> Option<(String, f64)> {
    let text = std::fs::read_to_string(last_path(base, name)).ok()?;
    let (session, usd) = text.trim().split_once(' ')?;
    Some((session.to_string(), usd.parse().ok()?))
}

fn forward_cost(base: &Path, name: &str, payload: &Value) -> crate::Result<()> {
    let Some((session, usd)) = reported_cost(payload) else {
        return Ok(());
    };
    if !worth_reporting(read_last(base, name).as_ref(), &session, usd) {
        return Ok(());
    }
    let line = serde_json::json!({ "cmd": "cost", "name": name, "session_id": session, "usd": usd });
    crate::control::append(base, &line.to_string())?;
    let path = last_path(base, name);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, format!("{session} {usd}"))?;
    Ok(())
}

/// The status line command from the operator's own claude settings, if any.
fn operator_command() -> Option<String> {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))?;
    let text = std::fs::read_to_string(dir.join("settings.json")).ok()?;
    let settings: Value = serde_json::from_str(&text).ok()?;
    settings["statusLine"]["command"].as_str().map(str::to_string)
}

/// Run the operator's status line with the same payload and let its output
/// through. Returns false if it couldn't be run.
fn hand_over(command: &str, payload: &str) -> bool {
    let child = Command::new("sh")
        .arg("-c")
        .arg(command)
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }
    child.wait().is_ok_and(|s| s.success())
}

/// Entry point for `aviary statusline --name <agent>` (payload on stdin).
pub fn run(args: &[String], base: &Path) -> crate::Result<()> {
    let name = match args {
        [flag, name] if flag == "--name" && crate::card::valid_name(name) => name,
        _ => return Err("usage: aviary statusline --name <agent>  (claude's payload on stdin)".into()),
    };
    let mut payload = String::new();
    std::io::stdin().read_to_string(&mut payload)?;

    // Reporting is best-effort: a bus hiccup must not blank the status line.
    if let Ok(parsed) = serde_json::from_str::<Value>(&payload) {
        let _ = forward_cost(base, name, &parsed);
    }

    let handed_over = operator_command().is_some_and(|cmd| hand_over(&cmd, &payload));
    if !handed_over {
        println!("aviary · {name}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SESSION: &str = "0f3a9c2e-1111-4222-8333-444455556666";

    #[test]
    fn reads_claudes_own_total_from_the_payload() {
        let payload = json!({ "session_id": SESSION, "cost": { "total_cost_usd": 1.25 } });

        assert_eq!(reported_cost(&payload), Some((SESSION.to_string(), 1.25)));
    }

    #[test]
    fn a_payload_without_a_cost_reports_nothing() {
        assert_eq!(reported_cost(&json!({ "session_id": SESSION })), None);
        assert_eq!(reported_cost(&json!({ "cost": { "total_cost_usd": 1.0 } })), None);
        assert_eq!(
            reported_cost(&json!({ "session_id": SESSION, "cost": { "total_cost_usd": -1.0 } })),
            None
        );
    }

    #[test]
    fn repeats_and_tiny_moves_are_not_resent_but_a_new_conversation_is() {
        let last = (SESSION.to_string(), 1.00);

        assert!(worth_reporting(None, SESSION, 0.0));
        assert!(!worth_reporting(Some(&last), SESSION, 1.00));
        assert!(!worth_reporting(Some(&last), SESSION, 1.004));
        assert!(worth_reporting(Some(&last), SESSION, 1.02));
        assert!(worth_reporting(Some(&last), "another-conversation", 0.0));
    }

    #[test]
    fn forwarding_writes_one_bus_line_per_real_change() {
        let base = std::env::temp_dir().join(format!("aviary-statusline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let at = |usd: f64| json!({ "session_id": SESSION, "cost": { "total_cost_usd": usd } });

        forward_cost(&base, "alpha", &at(0.50)).unwrap();
        forward_cost(&base, "alpha", &at(0.50)).unwrap();
        forward_cost(&base, "alpha", &at(0.75)).unwrap();

        let bus = std::fs::read_to_string(crate::control::control_path(&base)).unwrap();
        assert_eq!(bus.lines().count(), 2, "{bus}");
        assert!(bus.lines().all(|l| l.contains(r#""cmd":"cost""#)));
        let _ = std::fs::remove_dir_all(&base);
    }
}
