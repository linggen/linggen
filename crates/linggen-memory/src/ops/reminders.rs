//! Every sentence memory says to an agent outside a tool's own text: the tier
//! rule, the capture nudge said every turn, the recall's line format and its
//! notes, and the open-task words of a session's start. One wording for every
//! host — Claude Code, Codex, Antigravity and Linggen's own agents — kept
//! here and nowhere else (Hanli 2026-12-11: the wording lives in the engine,
//! not in files beside the hooks). The hooks print what an answer carries;
//! the engine's prompt takes these constants (`ling_mem::reminders`).
//!
//! The `recall` verb (`memory_upkeep op=recall`) is where a turn's recall is
//! rendered: the rows of a search, then the notes, then the count line.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::AccountScope;
use crate::memory::Memory as Row;
use crate::ops::memory::dto::SearchRequest;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;

/// The tier rule as a literal, for the texts built with `concat!` (memory's
/// server text, `memory_add`'s `tier`, the engine's door text). [`TIER_RULE`]
/// is the same words.
#[macro_export]
macro_rules! tier_rule {
    () => {
        "Save with no tier (episodic): the nightly dream promotes only what is about the person or how they work everywhere and will hold for months. Plans, prices, release decisions, go-aheads and progress stay episodic, even in the user's words. Only \"remember this\" or a stated standing rule goes straight to semantic or core, with user_directed:true. Unsure: episodic."
    };
}

/// Where a row goes when it is saved: every surface that says it says these
/// words.
pub const TIER_RULE: &str = crate::tier_rule!();

/// Said after every turn's recall, rows or none: keep what is worth keeping.
pub const CAPTURE_REMINDER: &str = concat!(
    "Memory capture: before finishing this turn, recognize anything worth remembering. ",
    crate::tier_rule!(),
    " Anchor relative time to absolute dates (\"last month\" → \"2026-06\"). Nothing worth keeping? Skip silently."
);

/// What to do with a recalled row that is wrong: said under a turn's
/// recalled rows (one or more).
pub const RECONCILE_NOTE: &str = "Note: a recalled row is wrong if it disagrees with the user's turn, with what you see now (files, git, a tool result), or with another row. Handle it this turn; never silently. Own rows (from=agent): memory_add with replace_ids = current truth, no ask. User rows (from=user): ask one line \"memory says X, I now see Y\", then replace_ids + user_directed:true. Exact duplicates: memory_delete. If the user is steering memory, follow them.";

/// How an open task is moved on, said where the tasks are listed: a
/// session's start ([`OPEN_HEADER`]) and `task_get` ([`TASK_GET`]).
macro_rules! move_on_rule {
    () => {
        "When one moves on: memory_update THAT row by id: correct the top to what holds now, and add one line `[date] what changed`; status=active while you work on it, close when done or given up."
    };
}

/// The words that open a session's open tasks, said once at its start (and
/// again after a compaction), with one example line.
pub const OPEN_HEADER: &str = concat!(
    "## Open tasks\nThese are your open tasks (active first) — check them before work, continue the related ones. ",
    move_on_rule!(),
    "\nExample line: [2026-12-02] moved to Wednesday, \"a few days later\""
);

/// `task_get`'s description: Hanli's words first (2026-12-11), then how a
/// task is read, then the same rule.
pub const TASK_GET: &str = concat!(
    "These are your open tasks — check them before work, continue the related ones, set status close when done. ",
    "A task is a short-term memory row with status todo or active, active first; task_id reads one in full. ",
    move_on_rule!()
);

/// What opens the rows recalled for a task a host is handing to a helper
/// (the plugin's `recall-on-delegate.sh` prints the block).
pub const DELEGATED_HEADER: &str = "Recalled for the task you just delegated:";

/// The line under the open tasks when the start's budget left some out.
pub fn open_more(more: usize) -> String {
    format!("\n({more} more: task_get lists them)")
}

/// The count line every turn's recall ends with while a task is open:
/// how many, and the ones this turn's recall touched.
pub fn tasks_line(open: usize, touched: &[String]) -> String {
    let mut line = format!("Open tasks: {open} (task_get lists them).");
    if !touched.is_empty() {
        line.push_str(&format!(" This turn touches: {}.", touched.join(", ")));
    }
    line
}

/// One recalled row as the model reads it (and the chat's recall chip parses
/// it: `ui/src/lib/recallLines.mts`, held to this by the fixture
/// `ui/tests/fixtures/recall-line.txt`).
pub fn recall_line(row: &Row, score: f32) -> String {
    let open = if row.status.is_open() {
        ", not settled"
    } else {
        ""
    };
    let date = row.created_at.format("%Y-%m-%d");
    format!(
        "From memory ({}, from={}, {}, {date}{open}, score={score:.2}, id={}): {}",
        row.r#type.as_str(),
        row.origin.as_str(),
        row.host.as_deref().unwrap_or("unknown"),
        row.id,
        row.content.trim()
    )
}

/// A prompt shorter than this recalls nothing ("ok", "yes"): its search
/// would rank noise. The count line is still said.
const MIN_PROMPT_CHARS: usize = 8;

/// A turn's recall: a search, rendered.
#[derive(Debug, Deserialize)]
pub struct RecallRequest {
    /// The search the rows come from; `query` is the person's prompt.
    #[serde(flatten)]
    pub search: SearchRequest,
    /// Say the open-task count line. An app's own recall says no: it is
    /// held to the app's own rows, and the person's tasks are not the app's.
    #[serde(default = "yes")]
    pub tasks: bool,
    /// The rows are for a task the host is about to hand to a helper: the
    /// block is [`DELEGATED_HEADER`] and the rows' lines alone.
    #[serde(default)]
    pub delegated: bool,
}

fn yes() -> bool {
    true
}

/// The `recall` verb: `{rows, block, capture}`. `rows` are the search's
/// answer as `memory_search` gives it; `block` is what the model is shown
/// (the rows' lines, the reconcile note, the count line), empty when there is
/// nothing to say; `capture` the nudge said every turn. A prompt too short to
/// search, or an embedder still warming (with `skip_if_warming`), recalls no
/// rows and still says the count line: it needs no embedding.
pub(in crate::ops) async fn recall(state: &Memory, req: RecallRequest) -> Result<Value, MemError> {
    let scope_root = req.search.filters.scope_root.clone();
    let fitted = &req.search.filters.scope;
    let whose = AccountScope::from_args(fitted.account.clone(), fitted.home, fitted.all_accounts);
    let hits = if req.search.query.trim().chars().count() < MIN_PROMPT_CHARS {
        Vec::new()
    } else {
        match crate::ops::memory::read::search_hits(state, req.search).await {
            Ok(hits) => hits,
            Err(e) if matches!(e.code, crate::ErrorCode::WarmingUp) => Vec::new(),
            Err(e) => return Err(e),
        }
    };
    let mut lines: Vec<String> = hits
        .iter()
        .map(|h| recall_line(&h.memory, h.shown()))
        .collect();
    if req.delegated {
        if !lines.is_empty() {
            lines.insert(0, DELEGATED_HEADER.to_string());
        }
        return Ok(json!({
            "rows": crate::ops::memory::dto::scored_facts_public(&hits),
            "block": lines.join("\n"),
        }));
    }
    if !lines.is_empty() {
        lines.push(String::new());
        lines.push(RECONCILE_NOTE.to_string());
    }
    if req.tasks {
        let open = crate::ops::tasks::open_tasks(state, whose, scope_root.as_deref()).await?;
        if !open.is_empty() {
            let recalled: Vec<&Row> = hits.iter().map(|h| &h.memory).collect();
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.push(tasks_line(open.len(), &touched(&open, &recalled)));
        }
    }
    Ok(json!({
        "rows": crate::ops::memory::dto::scored_facts_public(&hits),
        "block": lines.join("\n"),
        "capture": CAPTURE_REMINDER,
    }))
}

/// The open tasks a turn's recall touched: a recalled row that is one, or
/// one whose links name a recalled row; in the tasks' order.
fn touched(open: &[Row], recalled: &[&Row]) -> Vec<String> {
    let ids: HashSet<&str> = recalled.iter().map(|r| r.id.as_str()).collect();
    open.iter()
        .filter(|t| {
            ids.contains(t.id.as_str())
                || t.links.iter().flatten().any(|l| ids.contains(l.as_str()))
        })
        .map(|t| t.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin, Status, Tier};
    use std::sync::Arc;

    /// The fixture the chat's recall chip parses (`ui/tests/recallLines.test.mts`)
    /// is this function's output: the line format is held in one place.
    #[test]
    fn the_recall_line_is_the_fixture_the_chip_parses() {
        let mut row = Row::new("move the vet visit", MemoryType::Decision, Origin::Agent);
        row.id = "o1VetVisit".into();
        row.host = Some("claude-code".into());
        row.status = Status::Todo;
        row.created_at = "2026-12-02T10:00:00Z".parse().unwrap();
        let mut plain = Row::new("Alex keeps bees", MemoryType::Fact, Origin::User);
        plain.id = "n2AlexBees".into();
        plain.created_at = "2026-11-01T10:00:00Z".parse().unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../ui/tests/fixtures/recall-line.txt");
        let want = std::fs::read_to_string(fixture).unwrap();
        let got = format!("{}\n{}\n", recall_line(&row, 0.9), recall_line(&plain, 0.8));
        assert_eq!(got, want);
    }

    async fn scratch() -> (tempfile::TempDir, Arc<Memory>) {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), "http://127.0.0.1:0".into())
            .await
            .unwrap();
        (dir, state)
    }

    async fn call(state: &Arc<Memory>, verb: &str, args: Value) -> Value {
        state
            .call(&crate::Who::Owner, verb, args)
            .await
            .unwrap()
            .into_result()
            .unwrap()
    }

    async fn recall_of(state: &Arc<Memory>, args: Value) -> Value {
        call(state, "recall", args).await
    }

    #[tokio::test]
    async fn a_short_prompt_still_says_the_count_and_nothing_else() {
        let (_dir, state) = scratch().await;
        let mut task = Row::new("pick the router", MemoryType::Fact, Origin::Agent);
        task.tier = Tier::Episodic;
        task.status = Status::Active;
        state
            .episodic
            .insert(std::slice::from_ref(&task))
            .await
            .unwrap();
        let got = recall_of(&state, json!({ "query": "ok" })).await;
        assert_eq!(got["block"], "Open tasks: 1 (task_get lists them).");
        assert_eq!(got["rows"], json!([]));
        assert_eq!(got["capture"], CAPTURE_REMINDER);
        let app = recall_of(&state, json!({ "query": "ok", "tasks": false })).await;
        assert_eq!(app["block"], "");
    }

    #[tokio::test]
    async fn the_count_line_names_the_tasks_this_turn_touches() {
        let (_dir, state) = scratch().await;
        let bees = call(&state, "add", json!({"content": "Alex keeps bees on the roof", "tier": "semantic", "user_directed": true, "from": "user"})).await;
        let bee_id = bees["fact"]["id"].as_str().unwrap().to_string();
        let linked = call(&state, "add", json!({"content": format!("move the hives\n[2026-12-11] waits on {bee_id}"), "episodic": true, "status": "active"})).await;
        let other = call(&state, "add", json!({"content": "renew the passport\n[2026-12-11] due in March", "episodic": true, "status": "todo", "type": "decision"})).await;
        let got = recall_of(
            &state,
            json!({ "query": "Alex keeps bees on the roof", "limit": 1 }),
        )
        .await;
        let block = got["block"].as_str().unwrap();
        assert!(
            block.starts_with("From memory (fact, from=user, "),
            "{block}"
        );
        assert!(block.contains(RECONCILE_NOTE), "{block}");
        let linked_id = linked["fact"]["id"].as_str().unwrap();
        assert!(
            block.ends_with(&format!(
                "\n\nOpen tasks: 2 (task_get lists them). This turn touches: {linked_id}."
            )),
            "{block}"
        );
        assert!(!block.contains(other["fact"]["id"].as_str().unwrap()));
    }

    /// Rows recalled for a delegated task: the header and the rows' lines
    /// alone — no note, no count line, no capture nudge; nothing when no row
    /// is found.
    #[tokio::test]
    async fn a_delegated_recall_is_the_header_and_the_rows() {
        let (_dir, state) = scratch().await;
        call(&state, "add", json!({"content": "Alex keeps bees on the roof", "tier": "semantic", "user_directed": true, "from": "user"})).await;
        call(&state, "add", json!({"content": "move the hives\n[2026-12-11] asked", "episodic": true, "status": "active"})).await;
        let got = recall_of(&state, json!({ "query": "Alex keeps bees on the roof", "limit": 1, "delegated": true })).await;
        let block = got["block"].as_str().unwrap();
        let mut lines = block.lines();
        assert_eq!(lines.next(), Some(DELEGATED_HEADER), "{block}");
        assert!(lines.next().unwrap().starts_with("From memory (fact, from=user, "), "{block}");
        assert_eq!(lines.next(), None, "{block}");
        assert!(got.get("capture").is_none(), "{got}");
        let none = recall_of(&state, json!({ "query": "ok", "delegated": true })).await;
        assert_eq!(none["block"], "");
    }
}
