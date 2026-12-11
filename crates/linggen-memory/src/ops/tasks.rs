//! Tasks: the person's unfinished business, kept as short-term memory rows
//! with an open status (`doc/memory-spec.md` § "Decided 2026-12-11: tasks").
//! [`tasks_of`] is the one query every reader of them asks — `task_get`,
//! session start's open block and the recall's count line — so the number a
//! turn is told and the list `task_get` shows are the same rows.
//!
//! A task is short-term (the episodic table) only: a long-term `todo` is an
//! old row to check and a long-term `close` a row checked (`settle`), never a
//! task.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::Memory as Row;
use crate::memory::scope;
use crate::memory::{AccountScope, Filters, SortOrder, Status};
use std::path::Path;
use crate::ops::memory::dto::{fact_public, AccountScopeDTO};
use crate::ops::memory::settle;
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use serde_json::{json, Value};

/// Tasks read per call before the cut.
const FETCH: usize = 500;

/// How many `task_get` lists when the caller names no count, and the most.
const DEFAULT_COUNT: usize = 20;
const MAX_COUNT: usize = 100;

/// Untouched this many days, a task is marked so.
const UNTOUCHED_DAYS: i64 = 2;

/// The most characters of a task's title or next line a list item carries.
const LINE_CHARS: usize = 160;

#[derive(Debug, Deserialize)]
pub struct TasksRequest {
    /// Whose tasks: the call's fitted account.
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
    /// One task (or any row of the caller's), in full.
    #[serde(default)]
    pub task_id: Option<String>,
    /// Only tasks with this status. Absent = the open ones.
    #[serde(default)]
    pub task_status: Option<Status>,
    /// How many to list; [`DEFAULT_COUNT`] when absent, at most [`MAX_COUNT`].
    #[serde(default)]
    pub count: Option<usize>,
    /// The session's root (host-filled): tasks filed under it, at its
    /// parents, and about the person — the rule a list reads by.
    #[serde(default)]
    pub scope_root: Option<String>,
}

/// The tasks of `whose` with one of `statuses`, seen from `scope_root`:
/// `active` first, then `todo`, then `close`; each newest touched first. A
/// root no row can be about (`$HOME`, `~/.linggen`, a temp dir) sees every
/// task of the person — where the day's talk and a home session stand.
pub(crate) async fn tasks_of(
    state: &Memory,
    whose: AccountScope,
    scope_root: Option<&str>,
    statuses: &[Status],
) -> Result<Vec<Row>, MemError> {
    let home = scope::home();
    let root = scope_root.filter(|r| scope::is_scope_dir(Path::new(r), &home));
    let filters = Filters {
        status: statuses.to_vec(),
        scope_root: root.map(str::to_string),
        ..Filters::of(whose)
    };
    let mut rows = state.episodic.list(&filters, SortOrder::Newest, FETCH, 0).await?;
    rows.sort_by(|a, b| {
        settle::work_order(a.status)
            .cmp(&settle::work_order(b.status))
            .then(b.activity_timestamp().cmp(&a.activity_timestamp()))
    });
    Ok(rows)
}

/// The open tasks: [`tasks_of`] with the open statuses.
pub(crate) async fn open_tasks(
    state: &Memory,
    whose: AccountScope,
    scope_root: Option<&str>,
) -> Result<Vec<Row>, MemError> {
    tasks_of(state, whose, scope_root, &open_statuses()).await
}

fn open_statuses() -> Vec<Status> {
    Status::NAMED.into_iter().filter(|s| s.is_open()).collect()
}


/// `task_get`: one row by `task_id`, in full; else the tasks, open ones by
/// default, as short items.
pub(in crate::ops) async fn tasks(state: &Memory, req: TasksRequest) -> Result<Value, MemError> {
    let whose = req.scope.scope();
    if let Some(id) = req.task_id.as_deref().filter(|id| !id.trim().is_empty()) {
        for store in [&state.store, &state.episodic] {
            if let Some(row) = store.get(id).await?.filter(|r| whose.admits(r)) {
                return Ok(json!({ "task": fact_public(&row) }));
            }
        }
        return Err(MemError::not_found(format!("no row with id {id}")));
    }
    let statuses = match req.task_status {
        Some(status) if status.is_none() => {
            return Err(MemError::bad_request("task_status is todo, active or close"))
        }
        Some(status) => vec![status],
        None => open_statuses(),
    };
    let rows = tasks_of(state, whose, req.scope_root.as_deref(), &statuses).await?;
    let count = req.count.unwrap_or(DEFAULT_COUNT).clamp(1, MAX_COUNT);
    let now = Utc::now();
    let items: Vec<Value> = rows.iter().take(count).map(|r| item(r, now)).collect();
    let mut out = json!({ "total": rows.len(), "tasks": items });
    if rows.len() > count {
        out["more"] = json!(rows.len() - count);
    }
    Ok(out)
}

/// A task's first line: its title.
pub(crate) fn title(row: &Row) -> String {
    let first = row.content.trim().lines().next().unwrap_or("").trim();
    first.chars().take(LINE_CHARS).collect()
}

/// What holds now and what is left: the first line after the title that is
/// not a `[date]` log line.
fn next_line(row: &Row) -> Option<String> {
    row.content
        .trim()
        .lines()
        .skip(1)
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('['))
        .map(|l| l.chars().take(LINE_CHARS).collect())
}

/// The local day a row was last written (`updated_at`, else `created_at`).
pub(crate) fn touched_day(row: &Row) -> String {
    let at: DateTime<Utc> = row.activity_timestamp();
    at.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

fn item(row: &Row, now: DateTime<Utc>) -> Value {
    let mut out = json!({
        "id": row.id,
        "status": row.status.as_str(),
        "title": title(row),
        "touched": touched_day(row),
    });
    if let Some(next) = next_line(row) {
        out["next"] = json!(next);
    }
    if let Some(scope) = &row.scope {
        out["scope"] = json!(scope);
    }
    if let Some(links) = row.links.as_ref().filter(|l| !l.is_empty()) {
        out["links"] = json!(links);
    }
    let idle = (now - row.activity_timestamp()).num_days();
    if row.status.is_open() && idle >= UNTOUCHED_DAYS {
        out["untouched_days"] = json!(idle);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin, Tier};
    use std::sync::Arc;

    async fn scratch() -> (tempfile::TempDir, Arc<Memory>) {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), "http://127.0.0.1:0".into())
            .await
            .unwrap();
        (dir, state)
    }

    fn task(content: &str, status: Status, touched_hours_ago: i64) -> Row {
        let mut r = Row::new(content, MemoryType::Fact, Origin::Agent);
        r.tier = Tier::Episodic;
        r.status = status;
        r.updated_at = Some(Utc::now() - chrono::Duration::hours(touched_hours_ago));
        r
    }

    async fn get(state: &Arc<Memory>, args: Value) -> Value {
        state
            .call(&crate::Who::Owner, "tasks", args)
            .await
            .unwrap()
            .into_result()
            .unwrap()
    }

    fn ids(v: &Value) -> Vec<String> {
        v["tasks"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect()
    }

    #[tokio::test]
    async fn the_open_tasks_come_active_first_then_newest_touched() {
        let (_dir, state) = scratch().await;
        let old_todo = task("old todo\nwaits on the vet\n[2026-12-01] opened", Status::Todo, 80);
        let new_todo = task("new todo", Status::Todo, 1);
        let active = task("being done", Status::Active, 50);
        let done = task("done", Status::Close, 0);
        let plain = task("a note", Status::None, 0);
        state
            .episodic
            .insert(&[old_todo.clone(), new_todo.clone(), active.clone(), done.clone(), plain])
            .await
            .unwrap();
        // A long-term todo is a row to check, never a task.
        let mut doubt = task("a doubt", Status::Todo, 0);
        doubt.tier = Tier::Semantic;
        state.store.insert(&[doubt]).await.unwrap();

        let open = get(&state, json!({})).await;
        assert_eq!(ids(&open), [active.id.clone(), new_todo.id.clone(), old_todo.id.clone()]);
        assert_eq!(open["total"], 3);
        let first_todo = &open["tasks"][2];
        assert_eq!(first_todo["title"], "old todo");
        assert_eq!(first_todo["next"], "waits on the vet");
        assert_eq!(first_todo["untouched_days"], 3);
        assert!(open["tasks"][1].get("untouched_days").is_none());

        let closed = get(&state, json!({ "task_status": "close" })).await;
        assert_eq!(ids(&closed), [done.id.clone()]);
        let one = get(&state, json!({ "count": 1 })).await;
        assert_eq!((ids(&one).len(), one["more"].as_u64()), (1, Some(2)));
        let full = get(&state, json!({ "task_id": old_todo.id })).await;
        assert_eq!(full["task"]["content"], old_todo.content);
    }

    #[tokio::test]
    async fn another_persons_tasks_are_not_listed_or_read() {
        let (_dir, state) = scratch().await;
        let mut theirs = task("Alex's task", Status::Todo, 0);
        theirs.account_id = Some("acct-alex".into());
        state.episodic.insert(std::slice::from_ref(&theirs)).await.unwrap();
        assert_eq!(get(&state, json!({})).await["total"], 0);
        let refused = state
            .call(&crate::Who::Owner, "tasks", json!({ "task_id": theirs.id }))
            .await
            .and_then(|reply| reply.into_result());
        assert!(refused.is_err());
    }

    #[tokio::test]
    async fn task_get_and_the_session_starts_open_block_are_one_list() {
        let (_dir, state) = scratch().await;
        let here = task("here", Status::Todo, 1);
        let mut elsewhere = task("elsewhere", Status::Active, 0);
        elsewhere.scope = Some("/w/other".into());
        let mut there = task("there", Status::Active, 2);
        there.scope = Some("/w/proj/sub".into());
        state.episodic.insert(&[here.clone(), elsewhere, there.clone()]).await.unwrap();
        let listed = get(&state, json!({ "scope_root": "/w/proj" })).await;
        let start = state
            .call(&crate::Who::Owner, "session_start", json!({ "cwd": "/w/proj", "root": "/w/proj" }))
            .await
            .unwrap()
            .into_result()
            .unwrap();
        let shown: Vec<String> = start["open"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(ids(&listed), [there.id.clone(), here.id.clone()]);
        assert_eq!(shown, ids(&listed));
    }
}
