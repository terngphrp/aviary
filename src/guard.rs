//! `aviary guard` — a PreToolUse hook that keeps a claude agent's file writes
//! inside its own worktree.
//!
//! Agents run with permissions bypassed so they never stall on a prompt, but a
//! worktree is only a directory, not a sandbox: nothing else stops an agent
//! from editing the main checkout or a sibling's worktree. A hook is code, so
//! unlike an instruction in the prompt it runs every time.
//!
//! Scope: the file-writing tools only. Shell commands aren't inspected, so a
//! `Bash` call can still write anywhere. This catches an agent wandering off,
//! not one determined to get out.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

/// Tools whose target path we check.
pub const WRITE_TOOLS: [&str; 4] = ["Write", "Edit", "MultiEdit", "NotebookEdit"];

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Deny(String),
}

/// Decide one PreToolUse hook call for the agent living in `worktree`.
/// `scratch` are extra directories it may write to (temp dirs and the like).
///
/// Order matters: the agent's own worktree is always allowed, the rest of the
/// project it was cut from (main checkout, sibling worktrees) is always denied
/// even if the project happens to sit under a scratch dir, then scratch.
pub fn check(hook_input: &Value, worktree: &Path, scratch: &[PathBuf]) -> Verdict {
    let tool = hook_input["tool_name"].as_str().unwrap_or_default();
    if !WRITE_TOOLS.contains(&tool) {
        return Verdict::Allow;
    }
    let input = &hook_input["tool_input"];
    let Some(raw) = input["file_path"].as_str().or_else(|| input["notebook_path"].as_str()) else {
        return Verdict::Allow;
    };

    // A relative path with no cwd to anchor it is read against the worktree.
    let cwd = hook_input["cwd"].as_str().filter(|c| !c.is_empty());
    let anchored = cwd.map(Path::new).unwrap_or(worktree).join(raw);
    let deny = |shown: &Path| {
        Verdict::Deny(format!(
            "aviary: {tool} blocked — {} is outside this agent's worktree ({}). \
             Keep changes inside the worktree. If the task truly needs that file, stop and \
             say so; the operator will decide.",
            shown.display(),
            worktree.display()
        ))
    };

    let (Some(target), Some(home)) = (resolve(&anchored), resolve(worktree)) else {
        return deny(&anchored);
    };
    if target.starts_with(&home) {
        return Verdict::Allow;
    }
    if project_root(&home).is_some_and(|project| target.starts_with(project)) {
        return deny(&target);
    }
    if scratch.iter().filter_map(|dir| resolve(dir)).any(|dir| target.starts_with(dir)) {
        return Verdict::Allow;
    }
    deny(&target)
}

/// The project a worktree belongs to: `<project>/.aviary/worktrees/<name>`.
fn project_root(worktree: &Path) -> Option<&Path> {
    let worktrees = worktree.parent()?;
    let aviary = worktrees.parent()?;
    (worktrees.ends_with("worktrees") && aviary.ends_with(".aviary")).then(|| aviary.parent())?
}

/// Symlink hops we'll follow before giving up (the kernel's own limit is ~40).
const MAX_LINK_HOPS: u8 = 40;

/// Where a path really lands, whether or not it exists yet. Walks it one
/// component at a time the way the kernel does, so `link/..` means the parent
/// of the link's target and a dangling link still counts as its target.
/// `None` = too many link hops; treat as untrusted.
fn resolve(path: &Path) -> Option<PathBuf> {
    resolve_from(PathBuf::new(), path, &mut 0)
}

fn resolve_from(mut real: PathBuf, path: &Path, hops: &mut u8) -> Option<PathBuf> {
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => real = PathBuf::from(part.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                real.pop();
            }
            Component::Normal(name) => {
                let next = real.join(name);
                match std::fs::read_link(&next) {
                    // A link target is itself a path to walk, from the link's directory.
                    Ok(target) => {
                        *hops += 1;
                        if *hops > MAX_LINK_HOPS {
                            return None;
                        }
                        real = resolve_from(real, &target, hops)?;
                    }
                    Err(_) => real = next,
                }
            }
        }
    }
    Some(real)
}

/// Entry point for `aviary guard --root <worktree>`: read the hook payload on
/// stdin, exit 2 with the reason on stderr to block the tool call.
pub fn run_guard(args: &[String]) -> crate::Result<()> {
    let root = match args {
        [flag, root] if flag == "--root" => PathBuf::from(root),
        _ => return Err("usage: aviary guard --root <worktree>  (hook payload on stdin)".into()),
    };

    let mut payload = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut payload)?;
    // A payload we can't read means the hook format changed under us. Let the
    // call through rather than freeze every agent, but say so loudly.
    let Ok(hook_input) = serde_json::from_str::<Value>(&payload) else {
        eprintln!("aviary guard: unreadable hook payload, not checking this call");
        return Ok(());
    };

    let home = std::env::var_os("HOME").map(PathBuf::from);
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home.map(|h| h.join(".claude")));
    let scratch = scratch_roots(std::env::temp_dir(), claude_dir.as_deref());

    if let Verdict::Deny(why) = check(&hook_input, &root, &scratch) {
        eprintln!("{why}");
        std::process::exit(BLOCK_EXIT_CODE);
    }
    Ok(())
}

/// Exit status Claude Code treats as "block this tool call, show stderr to the model".
const BLOCK_EXIT_CODE: i32 = 2;

/// Parts of claude's config dir an agent writes during normal work. The rest
/// (settings, hooks, agents, rules) stays off limits: an agent that could edit
/// those could switch this guard off for the next session.
const CLAUDE_WORK_DIRS: [&str; 3] = ["projects", "plans", "todos"];

/// Places agents legitimately write outside their worktree: temp dirs for
/// previews, and claude's own memory/plan/todo folders.
fn scratch_roots(temp: PathBuf, claude_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = vec![temp, PathBuf::from("/tmp")];
    if let Some(dir) = claude_dir {
        roots.extend(CLAUDE_WORK_DIRS.iter().map(|sub| dir.join(sub)));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `<root>/proj/.aviary/worktrees/alpha`, laid out like a real project.
    fn sandbox(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("aviary-guard-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let wt = root.join("proj/.aviary/worktrees/alpha");
        std::fs::create_dir_all(&wt).unwrap();
        (root, wt)
    }

    fn write_to(path: &Path, cwd: &Path) -> Value {
        json!({
            "tool_name": "Write",
            "cwd": cwd,
            "tool_input": { "file_path": path, "content": "x" }
        })
    }

    fn verdict_for(path: &Path, wt: &Path) -> Verdict {
        check(&write_to(path, wt), wt, &[])
    }

    #[test]
    fn allows_a_new_file_inside_the_worktree() {
        let (root, wt) = sandbox("inside");

        assert_eq!(verdict_for(&wt.join("src/new/file.rs"), &wt), Verdict::Allow);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn denies_a_write_to_a_sibling_worktree() {
        let (root, wt) = sandbox("sibling");
        let other = root.join("proj/.aviary/worktrees/beta/main.rs");

        let verdict = verdict_for(&other, &wt);

        assert!(matches!(verdict, Verdict::Deny(why) if why.contains("beta/main.rs")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn denies_dot_dot_escapes_and_resolves_relative_paths_from_cwd() {
        let (root, wt) = sandbox("dotdot");

        assert!(matches!(verdict_for(Path::new("../beta/x.rs"), &wt), Verdict::Deny(_)));
        assert_eq!(verdict_for(Path::new("notes.md"), &wt), Verdict::Allow);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_relative_path_without_cwd_is_read_against_the_worktree() {
        let (root, wt) = sandbox("nocwd");
        let payload = |path: &str| json!({ "tool_name": "Write", "tool_input": { "file_path": path } });

        assert_eq!(check(&payload("notes.md"), &wt, &[]), Verdict::Allow);
        assert!(matches!(check(&payload("../../x.rs"), &wt, &[]), Verdict::Deny(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn denies_a_symlink_that_points_out_of_the_worktree() {
        let (root, wt) = sandbox("symlink");
        let outside = root.join("outside/deep");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, wt.join("link")).unwrap();

        // through the link, and back up out of its target (not back into the worktree)
        assert!(matches!(verdict_for(&wt.join("link/x.rs"), &wt), Verdict::Deny(_)));
        assert!(matches!(verdict_for(&wt.join("link/../x.rs"), &wt), Verdict::Deny(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn denies_a_dangling_symlink_whose_target_is_outside() {
        let (root, wt) = sandbox("dangling");
        std::os::unix::fs::symlink(root.join("not-created-yet.txt"), wt.join("link")).unwrap();

        assert!(matches!(verdict_for(&wt.join("link"), &wt), Verdict::Deny(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_loop_is_denied_rather_than_followed_forever() {
        let (root, wt) = sandbox("loop");
        std::os::unix::fs::symlink(wt.join("b"), wt.join("a")).unwrap();
        std::os::unix::fs::symlink(wt.join("a"), wt.join("b")).unwrap();

        assert!(matches!(verdict_for(&wt.join("a/x.rs"), &wt), Verdict::Deny(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scratch_dirs_are_allowed_but_never_the_rest_of_the_project() {
        let (root, wt) = sandbox("scratch");
        // The whole sandbox sits under a scratch dir, as a project in /tmp would.
        let scratch = [root.clone()];
        let preview = write_to(&root.join("preview.html"), &wt);
        let main_checkout = write_to(&root.join("proj/src/main.rs"), &wt);
        let sibling = write_to(&root.join("proj/.aviary/worktrees/beta/x.rs"), &wt);

        assert_eq!(check(&preview, &wt, &scratch), Verdict::Allow);
        assert!(matches!(check(&main_checkout, &wt, &scratch), Verdict::Deny(_)));
        assert!(matches!(check(&sibling, &wt, &scratch), Verdict::Deny(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn claude_settings_and_hooks_are_not_scratch() {
        let claude = Path::new("/home/u/.claude");

        let roots = scratch_roots(PathBuf::from("/var/tmp"), Some(claude));

        assert!(roots.contains(&claude.join("projects")));
        assert!(!roots.iter().any(|r| claude.join("settings.json").starts_with(r)));
        assert!(!roots.iter().any(|r| claude.join("hooks/x.sh").starts_with(r)));
    }

    #[test]
    fn ignores_tools_that_do_not_write_files() {
        let (root, wt) = sandbox("read");
        let input = json!({
            "tool_name": "Read",
            "cwd": wt,
            "tool_input": { "file_path": "/etc/hosts" }
        });

        assert_eq!(check(&input, &wt, &[]), Verdict::Allow);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn checks_the_notebook_path_field_too() {
        let (root, wt) = sandbox("notebook");
        let input = json!({
            "tool_name": "NotebookEdit",
            "cwd": wt,
            "tool_input": { "notebook_path": root.join("elsewhere.ipynb") }
        });

        assert!(matches!(check(&input, &wt, &[]), Verdict::Deny(_)));
        let _ = std::fs::remove_dir_all(&root);
    }
}
