//! A commit that names a task, from Linggen's own Bash: the engine's side of
//! what the plugin's `hooks/commit-task.sh` does for Claude Code. After a
//! Bash that ran `git commit` and succeeded, the last commit is read in the
//! session's cwd (which follows `cd`) and, when its message has a `Task:`
//! line, forwarded to memory as `memory_upkeep op=task_commit`. Memory reads
//! the trailers and moves the tasks (`ling_mem` `ops/tasks.rs`); nothing is
//! decided here. Best effort: a failure here never fails the Bash.

use super::memory_mcp::augment;
use super::{ToolResult, Tools};
use crate::mcp_client::{qualify, registry, BUILTIN_MEMORY};
use serde_json::{json, Value};
use std::time::Duration;

/// How long the commit's forward may hold the Bash's answer.
const FORWARD_TIMEOUT: Duration = Duration::from_secs(5);

/// Does this command commit? A plain reading: `git` and `commit` in it.
fn commits(cmd: &str) -> bool {
    cmd.contains("git ") && cmd.contains("commit")
}

/// Does the message have a trailer line memory may act on?
fn names_a_task(message: &str) -> bool {
    message
        .lines()
        .any(|l| l.trim_start().get(..5).is_some_and(|h| h.eq_ignore_ascii_case("task:")))
}

/// After a Bash: forward the last commit when the command committed, and say
/// on the result what moved.
pub(super) async fn after_bash(tools: &Tools, cmd: &str, result: &mut ToolResult) {
    let ToolResult::CommandOutput { exit_code: Some(0), stdout, .. } = result else {
        return;
    };
    if !commits(cmd) {
        return;
    }
    let Some((sha, message)) = last_commit(tools).await else {
        return;
    };
    if !names_a_task(&message) {
        return;
    }
    let args = json!({ "op": "task_commit", "message": message, "sha": sha });
    let tool = qualify(BUILTIN_MEMORY, "memory_upkeep");
    // This session's identity goes on it as on any memory call it makes: a
    // task another session has active is not moved by this commit.
    let args = match augment(tools, &tool, args).await {
        Ok(args) => args,
        Err(e) => return tracing::warn!("commit trailer not forwarded: {e}"),
    };
    let call = registry().call(&tool, args);
    let answer = match tokio::time::timeout(FORWARD_TIMEOUT, call).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(e)) => return tracing::warn!("commit trailer not forwarded: {e}"),
        Err(_) => return tracing::warn!("commit trailer not forwarded: memory did not answer"),
    };
    if let Some(said) = moved(&answer) {
        stdout.push_str(&format!("\nLinggen recorded commit {} on task: {said}.\n", &sha[..7]));
    }
    for why in held(&answer) {
        stdout.push_str(&format!("\nLinggen did not record commit {} on a task: {why}\n", &sha[..7]));
    }
}

/// The last commit in the session's cwd: its hash and whole message.
async fn last_commit(tools: &Tools) -> Option<(String, String)> {
    let out = tokio::process::Command::new("git")
        .arg("-C")
        .arg(tools.cwd())
        .args(["log", "-1", "--format=%H%n%B"])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (sha, message) = text.split_once('\n')?;
    (sha.len() >= 7).then(|| (sha.to_string(), message.to_string()))
}

/// The tasks memory advanced or closed, as `id action, …`.
fn moved(answer: &str) -> Option<String> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let said: Vec<String> = v["tasks"]
        .as_array()?
        .iter()
        .filter(|t| matches!(t["action"].as_str(), Some("advanced" | "closed")))
        .map(|t| format!("{} {}", t["id"].as_str().unwrap_or(""), t["action"].as_str().unwrap_or("")))
        .collect();
    (!said.is_empty()).then(|| said.join(", "))
}

/// What memory said of each task another session has active.
fn held(answer: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(answer) else {
        return Vec::new();
    };
    v["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["action"].as_str() == Some("held"))
        .filter_map(|t| t["note"].as_str().map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_with_a_task_line_is_forwarded_and_what_moved_is_said() {
        assert!(commits("cd x && git -c user.name=a commit -m 'y' -- a.rs"));
        assert!(!commits("git status"));
        assert!(names_a_task("fix\n\nTask: abcdefghij\n"));
        assert!(names_a_task("fix\n\n  task: abcdefghij close"));
        assert!(!names_a_task("fix the task: list\nTasks: abcdefghij"));
        let answer = r#"{"tasks":[{"id":"a1","action":"advanced"},{"id":"b2","action":"already"},{"id":"c3","action":"closed"}]}"#;
        assert_eq!(moved(answer).as_deref(), Some("a1 advanced, c3 closed"));
        assert_eq!(moved(r#"{"tasks":[{"id":"a1","action":"not_found"}]}"#), None);
        let refused = r#"{"tasks":[{"id":"a1","action":"held","note":"NOT YOURS"},{"id":"b2","action":"closed"}]}"#;
        assert_eq!(held(refused), ["NOT YOURS"]);
        assert_eq!(moved(refused).as_deref(), Some("b2 closed"));
    }
}
