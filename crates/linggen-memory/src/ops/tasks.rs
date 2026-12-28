//! Tasks: the person's unfinished business, kept as short-term memory rows
//! with an open status (`doc/memory-spec.md` § "Decided 2026-12-11: tasks").
//! [`tasks_of`] is the one query every reader of them asks — `task_get`,
//! session start's open block, the recall's next todo and the Stop hook's
//! words — so what a turn is told and the list `task_get` shows are the same rows.
//!
//! A task is short-term (the episodic table) only: a long-term `todo` is an
//! old row to check and a long-term `close` a row checked (`settle`), never a
//! task.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::Memory as Row;
use crate::memory::{scope, AccountScope, Filters, RecallScope, SortOrder, Status};
use crate::ops::memory::dto::{fact_public, AccountScopeDTO, WriterDTO};
use crate::ops::memory::{claim, links, settle};
use crate::ops::reminders;
use chrono::{DateTime, Local, NaiveDate, Utc};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;


/// How many `task_get` lists when the caller names no count, and the most.
/// The most is the wall page's need (`TASKS_MAX` in `memoryApi.mts`): a busy
/// week closes more than 200 tasks, and the page counts what it is given.
const DEFAULT_COUNT: usize = 20;
const MAX_COUNT: usize = 1000;

/// Untouched this many days, a task is marked so.
const UNTOUCHED_DAYS: i64 = 2;

/// The most characters of a task's title or next line a list item carries.
const LINE_CHARS: usize = 160;

/// The most characters of a linked task's title an item carries: a label on
/// a card, kept short since every agent's `task_get` reads it too.
const LINK_TITLE_CHARS: usize = 60;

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
    /// The session's root (host-filled): the tasks filed under it come
    /// first ([`tasks_of`]).
    #[serde(default)]
    pub scope_root: Option<String>,
    /// A host's own call when a session stops (hidden from models): the
    /// session's id. Lists only the `active` tasks it last wrote and the
    /// reminder to settle them ([`held_by`]).
    #[serde(default)]
    pub held_by: Option<String>,
    /// Put the manager brief first in the answer ([`brief_text`]).
    #[serde(default)]
    pub brief: bool,
}

/// The tasks of `whose` with one of `statuses`. Tasks are the person's, not
/// a project's (Hanli 2026-12-11): every session lists all of them, the ones
/// filed under `scope_root` first. Only an app's own session still sees its
/// own rows alone, and apps' rows stay out of every other list — the rule a
/// search runs by ([`Filters::for_search`]). Within each group `active`
/// first, then `todo`, then `close`; todos oldest decided first, the rest
/// newest touched first ([`settle::oldest_first`]).
pub(crate) async fn tasks_of(
    state: &Memory,
    whose: AccountScope,
    scope_root: Option<&str>,
    statuses: &[Status],
) -> Result<Vec<Row>, MemError> {
    // Every reader asks here, so none is shown a task that has lapsed.
    expire_untouched(state).await;
    let (filters, _) = Filters {
        status: statuses.to_vec(),
        scope_root: scope_root.map(str::to_string),
        ..Filters::of(whose)
    }
    .for_search();
    // Every one: the count said is the count there is. The store reads every
    // matching row before it cuts a page anyway (`MemoryStore::list`).
    let mut rows = state.episodic.list(&filters, SortOrder::Newest, usize::MAX, 0).await?;
    let home = scope::home();
    let root = scope_root.and_then(|r| scope::expand(r, &home));
    let elsewhere = |row: &Row| !filed_under(row, root.as_deref(), &home);
    rows.sort_by(|a, b| {
        elsewhere(a)
            .cmp(&elsewhere(b))
            .then(settle::work_order(a.status).cmp(&settle::work_order(b.status)))
            .then_with(|| match settle::oldest_first(a.status) {
                true => a.created_at.cmp(&b.created_at),
                false => b.activity_timestamp().cmp(&a.activity_timestamp()),
            })
    });
    Ok(rows)
}

/// Active tasks untouched for [`settle::ACTIVE_FOR_HOURS`] go back to `todo`
/// with a line saying so (`doc/memory-spec.md` § tasks). Run by the upkeep
/// tick and at the start of every task read ([`tasks_of`]). The write names
/// no writer, so the last writer stays: the session that held the task takes
/// it back by writing its next line, and any other may claim the `todo` first.
/// Whoever's rows (the store's own bookkeeping, no person's read), on the
/// primary alone: a replica's copy changes by pulling the primary's. Never
/// fails a read: what cannot be written is logged and tried again. Returns
/// how many tasks it moved.
pub(crate) async fn expire_untouched(state: &Memory) -> usize {
    expire_untouched_at(state, Utc::now()).await
}

pub(crate) async fn expire_untouched_at(state: &Memory, now: DateTime<Utc>) -> usize {
    if state.replica.role() == crate::replica::Role::Replica {
        return 0;
    }
    let filters = settle::active_rows(AccountScope::Any);
    let active = match state.episodic.list(&filters, SortOrder::Newest, usize::MAX, 0).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("tasks: the active ones were not listed for expiry: {e}");
            return 0;
        }
    };
    let mut moved = 0;
    for listed in active.iter().filter(|r| settle::lapsed(r, now)) {
        match expire_one(state, &listed.id, now).await {
            Ok(true) => moved += 1,
            Ok(false) => {}
            Err(e) => tracing::warn!(task = %listed.id, "tasks: not moved back to todo: {}", e.message),
        }
    }
    moved
}

/// One lapsed task back to `todo`, read again first: a session that wrote to
/// it since the list keeps it. The vector stays as it was: the one line adds
/// nothing a search would find it by.
async fn expire_one(state: &Memory, id: &str, now: DateTime<Utc>) -> Result<bool, MemError> {
    let Some(row) = state.episodic.get(id).await?.filter(|r| settle::lapsed(r, now)) else {
        return Ok(false);
    };
    let patch = settle::untouched(&row, &settle::line_stamp());
    state.episodic.update(id, &patch).await?;
    // Its words and status changed: the dream judges it again.
    crate::ops::days::unmark_kept(&state.data_dir, id).await?;
    Ok(true)
}

/// The row is filed at `root` or under it. No root: none is.
fn filed_under(row: &Row, root: Option<&Path>, home: &Path) -> bool {
    let Some(root) = root else { return false };
    row.scope
        .as_deref()
        .and_then(|s| scope::expand(s, home))
        .is_some_and(|dir| dir.starts_with(root))
}

/// The task may be put before a session unasked — the next todo, a session
/// start's open tasks: it is about the project the session stands in. THE one
/// place that says so. Listing is another thing: `task_get` and the wall show
/// every task (they are the person's), but naming one to a session is asking it
/// to work on it, and a session in one project took up another's
/// (Hanli 2026-12-23: 「claude打开其他project的session, 也会被推任务墙的任务」).
///
/// About the project: filed at its root, below it, or at a folder that holds it
/// (`~/w/suite` for `~/w/suite/app`), though not at one right under `$HOME`,
/// which holds every project. A task with no folder is the person's own and is
/// told where no project is: a session with no root, or at `$HOME`.
fn at_hand(row: &Row, scope_root: Option<&str>, home: &Path) -> bool {
    let Some(root) = scope_root.and_then(|r| scope::expand(r, home)) else { return true };
    if RecallScope::of(&root.to_string_lossy(), home) == RecallScope::NoRoot {
        return true;
    }
    let Some(dir) = row.scope.as_deref().and_then(|s| scope::expand(s, home)) else { return false };
    let holds_all = home.starts_with(&dir) || dir.parent() == Some(home);
    dir.starts_with(&root) || (root.starts_with(&dir) && !holds_all)
}

/// The open tasks a session is told of when it starts: those [`at_hand`], and
/// how many open ones are elsewhere.
pub(crate) async fn open_here(
    state: &Memory,
    whose: AccountScope,
    scope_root: Option<&str>,
) -> Result<(Vec<Row>, usize), MemError> {
    let home = scope::home();
    let (here, elsewhere): (Vec<Row>, Vec<Row>) = open_tasks(state, whose, scope_root)
        .await?
        .into_iter()
        .partition(|r| at_hand(r, scope_root, &home));
    Ok((here, elsewhere.len()))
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
    if let Some(session) = req.held_by.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return held_by(state, whose, session, req.scope_root.as_deref()).await;
    }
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
            return Err(MemError::bad_request("task_status is todo, active, waiting or close"))
        }
        Some(status) => vec![status],
        None => open_statuses(),
    };
    let rows = tasks_of(state, whose.clone(), req.scope_root.as_deref(), &statuses).await?;
    let count = req.count.unwrap_or(DEFAULT_COUNT).clamp(1, MAX_COUNT);
    let shown = &rows[..count.min(rows.len())];
    let mut named: Vec<String> = shown.iter().flat_map(|r| r.links.iter().flatten().cloned()).collect();
    named.extend(shown.iter().filter_map(|r| start_of(&r.content)).flat_map(|s| s.ids));
    let linked = links::linked_now(state, &whose, &named).await?;
    let now = Utc::now();
    let items: Vec<Value> = shown.iter().map(|r| item(r, now, &linked)).collect();
    let mut out = json!({});
    if req.brief {
        let brief = brief_of(state, &whose).await?;
        out["brief"] = json!(brief.text);
        out["brief_is_default"] = json!(brief.is_default);
    }
    out["total"] = json!(rows.len());
    out["tasks"] = json!(items);
    if rows.len() > count {
        out["more"] = json!(rows.len() - count);
    }
    Ok(out)
}

/// The manager brief (Hanli 2026-12-16): the words `/linggen:taskwall` hands
/// the session that runs the task wall. The default is his, written here and
/// nowhere else (a test fails when a second file holds it); the text a person
/// saves on the wall page replaces it for their account. Fixed his
/// "subagnet" to "subagent".
const DEFAULT_BRIEF_ZH: &str = "请你作为项目经理，统一协调当前任务的开发、测试和发布。简单、明确的任务分派给小模型或子代理，省 token；适合交给其他 agent 的（如 Linggen、Codex、Grok Build），分配给它们并跟进结果。需要人确认的，交给人确认。持续推进，直到任务完成。";

/// The same words for a person Linggen writes to in any other language.
const DEFAULT_BRIEF_EN: &str = "Act as the project manager: coordinate the open tasks across development, testing and release. Hand simple, well-defined tasks to smaller models or subagents to save tokens; hand suitable ones to other agents (Linggen, Codex, Grok Build) and follow up on what they return. Anything that needs the person goes to them as a question. Keep going until the tasks are done.";

/// The default brief, in the language Linggen writes in for the person.
fn default_brief(state: &Memory) -> &'static str {
    if state.writes_chinese() { DEFAULT_BRIEF_ZH } else { DEFAULT_BRIEF_EN }
}

/// The most characters a saved brief holds.
const BRIEF_CHARS: usize = 2000;

/// The brief an account reads: what it saved, else [`default_brief`].
pub(crate) struct Brief {
    pub text: String,
    /// Nothing saved: the text is [`default_brief`]; the page shows it as
    /// the box's text, to edit from.
    pub is_default: bool,
}

/// `<data_dir>/memory/.taskwall.json`: `{"briefs": {<account key>: text}}`.
/// Read and written here only; a replica's pull copies the primary's file
/// whole (`replica::pull`, as for the days).
pub(crate) fn brief_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("memory").join(".taskwall.json")
}

/// One lock around every change to the file, and around a replica's copy of it.
static BRIEF_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

pub(crate) async fn brief_lock() -> tokio::sync::MutexGuard<'static, ()> {
    BRIEF_LOCK.lock().await
}

/// The slot an account's brief sits in ([`AccountScope::slot`]); the store's
/// own bookkeeping scope has none: a brief is a person's.
fn brief_slot(whose: &AccountScope) -> Result<String, MemError> {
    whose.slot().ok_or_else(|| MemError::bad_request("the brief is one account's: name it"))
}

async fn briefs(data_dir: &Path) -> serde_json::Map<String, Value> {
    let Ok(bytes) = tokio::fs::read(brief_path(data_dir)).await else {
        return Default::default();
    };
    let file: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    file.get("briefs").and_then(Value::as_object).cloned().unwrap_or_default()
}

pub(crate) async fn brief_of(state: &Memory, whose: &AccountScope) -> Result<Brief, MemError> {
    let slot = brief_slot(whose)?;
    let saved = briefs(&state.data_dir).await.get(&slot).and_then(Value::as_str).map(str::to_string);
    Ok(match saved.filter(|t| !t.trim().is_empty()) {
        Some(text) => Brief { text, is_default: false },
        None => Brief { text: default_brief(state).into(), is_default: true },
    })
}

#[derive(Debug, Deserialize)]
pub struct TaskBriefRequest {
    /// Whose brief: the call's fitted account.
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
    /// The words to save; blank gives the default back.
    pub text: String,
}

/// `task_brief`: save the account's brief (the wall page's one write);
/// answers what [`brief_of`] reads now.
pub(in crate::ops) async fn task_brief(state: &Memory, req: TaskBriefRequest) -> Result<Value, MemError> {
    let whose = req.scope.scope();
    let slot = brief_slot(&whose)?;
    let text = req.text.trim();
    if text.chars().count() > BRIEF_CHARS {
        return Err(MemError::bad_request(format!("the brief is at most {BRIEF_CHARS} characters")));
    }
    {
        let _guard = brief_lock().await;
        let mut all = briefs(&state.data_dir).await;
        if text.is_empty() {
            all.remove(&slot);
        } else {
            all.insert(slot, json!(text));
        }
        write_json(&brief_path(&state.data_dir), &json!({ "briefs": all })).await?;
    }
    let brief = brief_of(state, &whose).await?;
    Ok(json!({ "brief": brief.text, "brief_is_default": brief.is_default }))
}

/// The tasks `session` still holds: `active`, and it the last writer
/// ([`claim::holds`]). A host asks when the session stops; the reply is the
/// list and, when there are any, the reminder to settle each
/// ([`reminders::held_tasks`]), so the words stay here for every host.
async fn held_by(
    state: &Memory,
    whose: AccountScope,
    session: &str,
    scope_root: Option<&str>,
) -> Result<Value, MemError> {
    let open = open_tasks(state, whose.clone(), scope_root).await?;
    let rows: Vec<&Row> = open.iter().filter(|r| claim::holds(r, session)).collect();
    let now = Utc::now();
    let waited_on = awaited(state, &whose, rows.iter().copied()).await?;
    let items: Vec<Value> = rows.iter().map(|r| item(r, now, &waited_on)).collect();
    let mut out = json!({ "total": rows.len(), "tasks": items });
    if !rows.is_empty() {
        let held: Vec<(&str, String)> = rows.iter().map(|r| (r.id.as_str(), title(r))).collect();
        out["reminder"] = json!(reminders::held_tasks(&held));
    } else if let Some(next) = next_todo(state, &whose, &open, scope_root).await? {
        // Holding nothing, the session is told the next task to take
        // (Hanli 2026-12-17): the same line every turn's recall ends with.
        out["next"] = json!(next.id);
        out["reminder"] = json!(reminders::next_todo_line(&next.id, &todo_label(next)));
    }
    Ok(out)
}

/// The next task to take: the first `todo` in the tasks' order ([`tasks_of`]:
/// oldest decided first) of this project ([`at_hand`]) that can start today —
/// one whose 开始 line is not yet met is skipped ([`ready`]).
pub(crate) async fn next_todo<'a>(
    state: &Memory,
    whose: &AccountScope,
    open: &'a [Row],
    scope_root: Option<&str>,
) -> Result<Option<&'a Row>, MemError> {
    let home = scope::home();
    let todos: Vec<&Row> =
        open.iter().filter(|r| settle::to_take(r.status) && at_hand(r, scope_root, &home)).collect();
    let waited_on = awaited(state, whose, todos.iter().copied()).await?;
    let today = today();
    Ok(todos.into_iter().find(|r| ready(r, today, &waited_on)))
}

/// The most tasks one turn is told are near; the rest are a count.
const NEAR_MAX: usize = 5;

/// The open tasks whose 日子 is near on `day`: that day, the next, or past
/// (`doc/memory-spec.md` § Decided 2026-12-23: which task is brought up).
/// Asked at a person's turn in Ling's own talk, and answered until the host
/// says her reply is out ([`near_told`]), so a task is said once a day and a
/// turn cut off loses none. With none near the day is told at once: a task
/// written later that day waits for the next. Any folder's: they are the
/// person's. The nearest first, at most [`NEAR_MAX`], and how many more.
pub(crate) async fn near(state: &Memory, whose: &AccountScope, day: NaiveDate) -> Result<(Vec<Row>, usize), MemError> {
    let Some(slot) = whose.slot() else { return Ok((Vec::new(), 0)) };
    if told_days(&state.data_dir).await.get(&slot) == Some(&day) {
        return Ok((Vec::new(), 0));
    }
    let mut rows: Vec<(NaiveDate, Row)> = open_tasks(state, whose.clone(), None)
        .await?
        .into_iter()
        .filter_map(|r| Some((day_of(&r.content)?, r)))
        .filter(|(on, _)| (*on - day).num_days() <= 1)
        .collect();
    if rows.is_empty() {
        near_told(state, whose, day).await?;
    }
    rows.sort_by_key(|(on, _)| ((*on - day).num_days().abs(), *on));
    let more = rows.len().saturating_sub(NEAR_MAX);
    rows.truncate(NEAR_MAX);
    Ok((rows.into_iter().map(|(_, r)| r).collect(), more))
}

/// `<data_dir>/memory/.near-told.json`: `{<account key>: <the last day told>}`.
/// This machine's own (a replica does not pull it): it is what was said here.
fn told_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("memory").join(".near-told.json")
}

async fn told_days(data_dir: &Path) -> HashMap<String, NaiveDate> {
    match tokio::fs::read(told_path(data_dir)).await {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => HashMap::new(),
    }
}

/// The account was told of `day`'s near tasks: kept on disk, so neither a
/// later turn nor a restart says them again. The store's own bookkeeping
/// scope is no person's and keeps nothing.
pub(crate) async fn near_told(state: &Memory, whose: &AccountScope, day: NaiveDate) -> Result<(), MemError> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Some(slot) = whose.slot() else { return Ok(()) };
    let _guard = LOCK.lock().await;
    let mut told = told_days(&state.data_dir).await;
    told.insert(slot, day);
    write_json(&told_path(&state.data_dir), &told).await
}

/// A sidecar written whole: beside it first, then renamed over it.
async fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<(), MemError> {
    let failed = |e: std::io::Error| MemError::internal(anyhow::anyhow!(e));
    if let Some(dir) = path.parent() {
        tokio::fs::create_dir_all(dir).await.map_err(failed)?;
    }
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(value).expect("a sidecar serializes");
    tokio::fs::write(&tmp, bytes).await.map_err(failed)?;
    tokio::fs::rename(tmp, path).await.map_err(failed)
}

/// The most characters of a todo's first line its reminder carries when the
/// row has no summary (Hanli 2026-12-17: 「id和前20个字即可」).
const TODO_LABEL_CHARS: usize = 20;

/// What names a todo in a reminder: its summary when it has one, else the
/// first [`TODO_LABEL_CHARS`] characters of its title.
pub(crate) fn todo_label(row: &Row) -> String {
    if let Some(summary) = row.summary.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return summary.to_string();
    }
    let title = title(row);
    if title.chars().count() <= TODO_LABEL_CHARS {
        return title;
    }
    let cut: String = title.chars().take(TODO_LABEL_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// A task's first line: its title.
pub(crate) fn title(row: &Row) -> String {
    let first = row.content.trim().lines().next().unwrap_or("").trim();
    first.chars().take(LINE_CHARS).collect()
}

/// The person's requested action — the line `等你: …` (either colon), shared by
/// validation, task lists and reminders. A model often writes it as the
/// change's own dated line, or in the 「」 the rules quote it in: with no
/// line of its own, the newest dated one says it. (2026-12-22: one refused
/// for that eight times over never came to the person's question.)
pub(crate) fn waiting_for(content: &str) -> Option<&str> {
    let lines = || content.lines().skip(1).map(str::trim);
    let own = lines().find_map(waiting_mark);
    own.or_else(|| lines().filter_map(|line| waiting_mark(line.strip_prefix('[')?.split_once(']')?.1)).last())
}

fn waiting_mark(line: &str) -> Option<&str> {
    let line = line.trim().trim_start_matches("- ").trim_start_matches('「');
    let value = line.strip_prefix("等你:").or_else(|| line.strip_prefix("等你："))?;
    Some(value.trim().trim_end_matches('」')).filter(|value| !value.is_empty())
}

/// When a todo can start (Hanli 2026-12-17: 「加前置条件在正文」): the line
/// `开始: <date and/or task ids>` (either colon), a third content line of the
/// kind `等你` is. Whether it is met is decided at read time, never stored
/// ([`settle::start_met`]).
#[derive(Debug, PartialEq)]
pub(crate) struct Start {
    /// The line's value as written.
    pub value: String,
    /// Not before this local day.
    pub date: Option<NaiveDate>,
    /// Not while any of these is an open task.
    pub ids: Vec<String>,
}

/// The content lines that hold a date: `开始` says not before, `日子` says
/// when it is.
const START: &str = "开始";
const DAY: &str = "日子";

/// The value of the first `<name>:` line after the title, as written (maybe empty).
fn mark<'a>(content: &'a str, name: &str) -> Option<&'a str> {
    content.lines().skip(1).find_map(|line| mark_value(line, name)).map(str::trim)
}

/// What a `<name>: …` line (either colon) says.
fn mark_value<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let rest = line.trim().trim_start_matches("- ").strip_prefix(name)?;
    rest.strip_prefix(':').or_else(|| rest.strip_prefix('：'))
}

fn date(word: &str) -> Option<NaiveDate> {
    Some(word).filter(|w| w.len() == 10).and_then(|w| NaiveDate::parse_from_str(w, "%Y-%m-%d").ok())
}

/// The day a task is (`日子: 2026-12-30`): the dentist's, a deadline.
/// `None` when it has no such line, or one that is no date.
pub(crate) fn day_of(content: &str) -> Option<NaiveDate> {
    date(mark(content, DAY)?)
}

/// A start value as a [`Start`], or why not: words are spaces and commas
/// (`,` `，` `、`); `等` before an id is read and dropped; one date at most.
pub(crate) fn parse_start(value: &str) -> Result<Start, String> {
    let value = value.trim();
    let mut start = Start { value: value.to_string(), date: None, ids: Vec::new() };
    let words = value.split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | '、'));
    for word in words.filter_map(|w| Some(w.trim_start_matches('等')).filter(|w| !w.is_empty())) {
        if let Some(date) = date(word) {
            if start.date.replace(date).is_some() {
                return Err("开始: has two dates; name one".into());
            }
        } else if links::is_id(word) {
            start.ids.push(word.to_string());
        } else {
            return Err(format!("开始: \"{word}\" is not a date (YYYY-MM-DD) or a task id"));
        }
    }
    if start.date.is_none() && start.ids.is_empty() {
        return Err("开始: needs a date (YYYY-MM-DD) and/or task ids".into());
    }
    Ok(start)
}

/// The start condition a row's text states; `None` when it has no line or
/// the line is not one (such a row starts whenever: the write refused it).
pub(crate) fn start_of(content: &str) -> Option<Start> {
    parse_start(mark(content, START)?).ok()
}

/// The write-time check of the 开始 and 日子 lines, beside the one a waiting
/// task's `等你` gets: an open task's new or changed 日子 line must hold one
/// date, its 开始 line a date and/or ids of rows the writer can see. A line
/// the row already had is left alone, so a task whose awaited row is deleted
/// since can still be closed.
pub(crate) async fn check_dates(
    state: &Memory,
    whose: &AccountScope,
    status: Status,
    was: Option<&str>,
    content: &str,
) -> Result<(), MemError> {
    if !settle::open(status) {
        return Ok(());
    }
    let changed = |name| mark(content, name).filter(|value| was.and_then(|w| mark(w, name)) != Some(*value));
    if let Some(value) = changed(DAY).filter(|value| date(value).is_none()) {
        return Err(MemError::bad_request(format!("日子: \"{value}\" is not one date (YYYY-MM-DD)")));
    }
    let Some(value) = changed(START) else {
        return Ok(());
    };
    let start = parse_start(value).map_err(MemError::bad_request)?;
    let there = links::linked_now(state, whose, &start.ids).await?;
    match start.ids.iter().find(|id| !there.contains_key(*id)) {
        Some(id) => Err(MemError::bad_request(format!("开始: no row with id {id}"))),
        None => Ok(()),
    }
}

/// The rows the start lines of `rows` wait on, as they stand now (a deleted
/// one is absent, and absent counts as met).
async fn awaited(
    state: &Memory,
    whose: &AccountScope,
    rows: impl IntoIterator<Item = &Row>,
) -> Result<HashMap<String, Row>, MemError> {
    let ids: Vec<String> = rows.into_iter().filter_map(|r| start_of(&r.content)).flat_map(|s| s.ids).collect();
    links::linked_now(state, whose, &ids).await
}

/// Can this task start today? One with no start line always can.
fn ready(row: &Row, today: NaiveDate, awaited: &HashMap<String, Row>) -> bool {
    start_of(&row.content).is_none_or(|start| settle::start_met(&start, today, awaited))
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// What holds now and what is left: the first line after the title that is
/// not a `[YYYY-MM-DD HH:MM]` log line nor a bare heading (`NOW (2026-12-13):`, `Left:`),
/// a list mark taken off.
fn next_line(row: &Row) -> Option<String> {
    row.content
        .trim()
        .lines()
        .skip(1)
        .map(|l| l.trim().trim_start_matches("- ").trim())
        .find(|l| {
            !l.is_empty()
                && !l.starts_with('[')
                && waiting_mark(l).is_none()
                && mark_value(l, START).is_none()
                && mark_value(l, DAY).is_none()
                && !l.ends_with(':')
        })
        .map(|l| l.chars().take(LINE_CHARS).collect())
}

/// Why it stands as it does: the last `[YYYY-MM-DD HH:MM]` line, the newest change —
/// the board's reason line, so a card says what moved it last.
fn last_line(row: &Row) -> Option<String> {
    row.content
        .lines()
        .map(str::trim)
        .filter(|l| settle::log_line(l))
        .last()
        .map(|l| l.chars().take(LINE_CHARS).collect())
}

/// The local day a row was last written (`updated_at`, else `created_at`).
pub(crate) fn touched_day(row: &Row) -> String {
    let at: DateTime<Utc> = row.activity_timestamp();
    at.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

fn item(row: &Row, now: DateTime<Utc>, linked: &HashMap<String, Row>) -> Value {
    let mut out = json!({
        "id": row.id,
        "status": row.status.as_str(),
        "title": title(row),
        "touched": touched_day(row),
    });
    if settle::waiting(row.status) {
        if let Some(what) = waiting_for(&row.content) {
            out["waiting_for"] = json!(what);
        }
    }
    if let Some(start) = start_of(&row.content) {
        out["ready"] = json!(settle::start_met(&start, today(), linked));
        out["starts"] = json!(start.value);
    }
    if let Some(day) = day_of(&row.content) {
        out["day"] = json!(day);
    }
    if let Some(next) = next_line(row) {
        out["next"] = json!(next);
    }
    if let Some(last) = last_line(row) {
        out["last"] = json!(last);
    }
    if let Some(scope) = &row.scope {
        out["scope"] = json!(scope);
    }
    // Who wrote it last and when: an agent compares the session with its own
    // (`claim`): an active task another session wrote is not its to touch.
    if let Some((host, session)) = row.last_writer() {
        out["writer"] = json!({
            "host": host,
            "session": session,
            "age": claim::age(row.activity_timestamp(), now),
            // The same moment as a timestamp: the board words its own age
            // and marks a long-idle one from it, so the age does not go stale.
            "at": row.activity_timestamp().to_rfc3339(),
        });
    }
    if let Some(links) = row.links.as_ref().filter(|l| !l.is_empty()) {
        out["links"] = json!(links.iter().map(|id| link_item(id, linked.get(id))).collect::<Vec<_>>());
    }
    let idle = (now - row.activity_timestamp()).num_days();
    if row.status.is_open() && !settle::waiting(row.status) && idle >= UNTOUCHED_DAYS {
        out["untouched_days"] = json!(idle);
    }
    out
}

/// One of a task's links as the card shows it (Hanli 2026-12-13, row
/// dW9S5kvTso): a linked task with its status and a short title; any other
/// row — a rule, a decision, a fact, or one gone since — by its id alone.
/// Whether it is a task is the linked row's own status ([`settle::is_task`]),
/// never a mark the linking text makes.
fn link_item(id: &str, row: Option<&Row>) -> Value {
    match row.filter(|r| settle::is_task(r)) {
        Some(task) => json!({
            "id": id,
            "status": task.status.as_str(),
            "title": title(task).chars().take(LINK_TITLE_CHARS).collect::<String>(),
        }),
        None => json!({ "id": id }),
    }
}

// ── A commit that names a task ──────────────────────────────────────────────

/// `task_commit`: a commit whose message names tasks in a trailer line.
/// The plugin's hook (`hooks/commit-task.sh`, Claude Code's PostToolUse on
/// Bash) and Linggen's own Bash forward the commit; the store reads the
/// trailers and acts (`doc/memory-spec.md` § Decided 2026-12-11, Commits).
#[derive(Debug, Deserialize)]
pub struct TaskCommitRequest {
    /// Whose tasks: the call's fitted account. Another person's id is
    /// skipped as unknown.
    #[serde(flatten)]
    pub scope: AccountScopeDTO,
    /// The commit's whole message.
    pub message: String,
    /// The commit's hash.
    pub sha: String,
    /// The committing session (host-filled): a task another session has
    /// `active` is not moved by it (`ops::memory::claim`).
    #[serde(flatten)]
    pub by: WriterDTO,
}

/// The most characters of a commit's subject its line carries.
const SUBJECT_CHARS: usize = 120;

/// The tasks a commit message names, in order, each once: a line
/// `Task: <id>` advances it, `Task: <id> close` closes it (the word the
/// status uses). `Task:` and `close` in any case; an id is a row's id
/// (10 letters and digits); any other line is not a trailer.
pub(crate) fn trailers(message: &str) -> Vec<(String, bool)> {
    let mut named: Vec<(String, bool)> = Vec::new();
    for line in message.lines() {
        let line = line.trim();
        if !line.get(..5).is_some_and(|h| h.eq_ignore_ascii_case("task:")) {
            continue;
        }
        let mut words = line[5..].split_whitespace();
        let (Some(id), rest) = (words.next(), words.collect::<Vec<_>>()) else {
            continue;
        };
        let closes = match rest.as_slice() {
            [] => false,
            [word] if word.eq_ignore_ascii_case("close") => true,
            _ => continue,
        };
        if id.len() != 10 || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
            continue;
        }
        match named.iter_mut().find(|(seen, _)| seen == id) {
            Some(seen) => seen.1 |= closes,
            None => named.push((id.to_string(), closes)),
        }
    }
    named
}

/// What became of each task a commit named.
pub(in crate::ops) async fn task_commit(state: &Memory, req: TaskCommitRequest) -> Result<Value, MemError> {
    let sha = req.sha.trim();
    if sha.len() < 7 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(MemError::bad_request("sha is a commit hash"));
    }
    let short = &sha[..7];
    let subject: String = settle::one_line(req.message.lines().next().unwrap_or("")).chars().take(SUBJECT_CHARS).collect();
    let line = format!("commit {short} {subject}").trim_end().to_string();
    let whose = req.scope.scope();
    let writer = claim::Writer::of(&req.by, false);
    let mut said = Vec::new();
    for (id, closes) in trailers(&req.message) {
        // Boxed: the store's futures nest deep enough to overflow the
        // compiler's Send check on the router otherwise.
        let what = Box::pin(commit_on(state, &whose, &writer, &id, &line, short, closes)).await?;
        said.push(match what {
            Committed::Done(action) => json!({ "id": id, "action": action }),
            // Said per task: the tasks before it are written, and an error
            // here would drop their answers.
            Committed::Held(why) => json!({ "id": id, "action": "held", "note": why }),
        });
    }
    Ok(json!({ "tasks": said }))
}

/// The commit's line on one task, written by the store (the person's words
/// on the row are kept: one line is added, nothing rewritten). A commit
/// already on it (the hook runs again after a failed or amended commit) is
/// not written twice.
async fn commit_on(
    state: &Memory,
    whose: &AccountScope,
    writer: &claim::Writer,
    id: &str,
    line: &str,
    short: &str,
    closes: bool,
) -> Result<Committed, MemError> {
    use Committed::Done;
    let Some(row) = state.episodic.get(id).await?.filter(|r| whose.admits(r)) else {
        return Ok(Done("not_found"));
    };
    if !settle::is_task(&row) {
        return Ok(Done("not_a_task"));
    }
    if row.content.contains(&format!("commit {short}")) {
        return Ok(Done("already"));
    }
    // A task another session has active is not this commit's to move.
    if let Err(held) = claim::check_now(state, std::slice::from_ref(&row), writer) {
        return Ok(Committed::Held(held.message));
    }
    let mut patch = settle::committed(&row, &settle::line_stamp(), line, closes);
    claim::stamp(&mut patch, writer);
    if let Some(content) = patch.content.clone() {
        let vector = state.embedder().await?.embed_passage(content.clone()).await.map_err(MemError::internal)?;
        patch.vector = Some(Some(vector));
        patch.links = Some(crate::ops::memory::links::derive(state, whose, &content, id).await?);
    }
    let now = state
        .episodic
        .update(id, &patch)
        .await?
        .ok_or_else(|| MemError::not_found(format!("no row with id {id}")))?;
    // Its words and status changed: the dream judges it again.
    crate::ops::days::unmark_kept(&state.data_dir, id).await?;
    Ok(Done(if now.status.is_open() { "advanced" } else { "closed" }))
}

/// What a commit did to one task it named.
enum Committed {
    /// `advanced`, `closed`, `already`, `not_a_task` or `not_found`.
    Done(&'static str),
    /// Another session has it active; the claim's message.
    Held(String),
}

#[cfg(test)]
mod tests {
    use crate::hosted::scratch;
    use super::*;
    use crate::memory::{MemoryPatch, MemoryType, Origin, Tier};
    use std::sync::Arc;

    fn task(content: &str, status: Status, touched_hours_ago: i64) -> Row {
        let mut r = Row::new(content, MemoryType::Fact, Origin::Agent);
        r.tier = Tier::Episodic;
        r.status = status;
        r.updated_at = Some(Utc::now() - chrono::Duration::hours(touched_hours_ago));
        r
    }

    /// A card's next step skips a bare heading and a list mark (2026-12-13:
    /// cards read 「下一步 · NOW (2026-12-13):」).
    #[test]
    fn the_line_saying_what_it_waits_for_is_read_as_models_write_it() {
        for line in ["等你: try it", "- 等你：try it", "「等你: try it」", "[2026-12-22 01:45] 等你: try it", "[2026-12-22 01:47] 「等你: try it」"] {
            assert_eq!(waiting_for(&format!("Task\n{line}\n[2026-12-22 01:50] asked")), Some("try it"), "{line}");
        }
        assert_eq!(waiting_for("T\n[2026-12-01] 等你: old\n[2026-12-02] 等你: new"), Some("new"));
        assert_eq!(waiting_for("T\n等你: now\n[2026-12-02] 等你: then"), Some("now"));
        for none in ["T\n[2026-12-01] 等你:", "T\n等你: 」", "T\n[2026-12-01] asked, 等你: x", "等你: a title"] {
            assert_eq!(waiting_for(none), None, "{none}");
        }
    }

    #[test]
    fn the_next_step_skips_a_heading() {
        let row = task("Hive scale\nNOW (2026-12-13):\n- the second cell is wired\nLeft:\n[2026-12-01] opened", Status::Todo, 0);
        assert_eq!(next_line(&row).as_deref(), Some("the second cell is wired"));
        let plain = task("Hive scale\nNOW: waits on the vet", Status::Todo, 0);
        assert_eq!(next_line(&plain).as_deref(), Some("NOW: waits on the vet"));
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
    async fn the_open_tasks_come_active_first_then_the_oldest_todo() {
        let (_dir, state) = scratch().await;
        let mut old_todo = task("old todo\nwaits on the vet\n[2026-12-01] opened", Status::Todo, 80);
        old_todo.created_at = Utc::now() - chrono::Duration::days(9);
        // Touched last, decided later: it still comes after the older one.
        let new_todo = task("new todo", Status::Todo, 0);
        let active = task("being done", Status::Active, 1);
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
        assert_eq!(ids(&open), [active.id.clone(), old_todo.id.clone(), new_todo.id.clone()]);
        assert_eq!(open["total"], 3);
        let first_todo = &open["tasks"][1];
        assert_eq!(first_todo["title"], "old todo");
        assert_eq!(first_todo["next"], "waits on the vet");
        assert_eq!(first_todo["untouched_days"], 3);
        assert_eq!(first_todo["last"], "[2026-12-01] opened");
        assert!(open["tasks"][2].get("untouched_days").is_none());
        assert!(open["tasks"][2].get("last").is_none());

        let closed = get(&state, json!({ "task_status": "close" })).await;
        assert_eq!(ids(&closed), [done.id.clone()]);
        let one = get(&state, json!({ "count": 1 })).await;
        assert_eq!((ids(&one).len(), one["more"].as_u64()), (1, Some(2)));
        let full = get(&state, json!({ "task_id": old_todo.id })).await;
        assert_eq!(full["task"]["content"], old_todo.content);
    }

    /// A task's links say which are tasks, from the linked rows' own status
    /// (Hanli 2026-12-13, row dW9S5kvTso): a child task carries its status
    /// and title, a rule or a long-term row to check its id alone.
    #[tokio::test]
    async fn a_link_to_a_task_carries_its_status_and_any_other_link_its_id_alone() {
        let (_dir, state) = scratch().await;
        let child = task("Weigh the second hive\n[2026-12-12] scale ordered", Status::Active, 1);
        let done = task("Order the scale", Status::Close, 2);
        let note = task("Alex's hives face south", Status::None, 3);
        let mut rule = task("Never open a hive in the rain", Status::None, 5);
        rule.tier = Tier::Semantic;
        let mut doubt = task("Alex keeps three hives", Status::Todo, 5);
        doubt.tier = Tier::Semantic;
        let mut parent = task("Hive scale", Status::Todo, 0);
        parent.links = Some(vec![
            rule.id.clone(), child.id.clone(), note.id.clone(), done.id.clone(), doubt.id.clone(), "GoneGone01".into(),
        ]);
        state.episodic.insert(&[parent.clone(), child.clone(), done.clone(), note.clone()]).await.unwrap();
        state.store.insert(&[rule.clone(), doubt.clone()]).await.unwrap();

        let open = get(&state, json!({})).await;
        let card = open["tasks"].as_array().unwrap().iter().find(|t| t["id"] == parent.id.as_str()).unwrap();
        assert_eq!(
            card["links"],
            json!([
                { "id": rule.id },
                { "id": child.id, "status": "active", "title": "Weigh the second hive" },
                { "id": note.id },
                { "id": done.id, "status": "close", "title": "Order the scale" },
                { "id": doubt.id },
                { "id": "GoneGone01" },
            ])
        );
        // A link's own row with no links of its own carries none.
        let child_item = open["tasks"].as_array().unwrap().iter().find(|t| t["id"] == child.id.as_str()).unwrap();
        assert!(child_item.get("links").is_none());
    }

    /// A stopping session is told what it still holds: its own `active`
    /// tasks (the stored writer, or for an old row the creating session),
    /// not another session's, not a todo, and the words come with the list.
    #[tokio::test]
    async fn a_stopping_session_is_told_the_active_tasks_it_holds() {
        let (_dir, state) = scratch().await;
        let held = |status, writer: Option<&str>, created: Option<&str>, text: &str| {
            let mut r = task(text, status, 1);
            r.writer_session = writer.map(str::to_string);
            r.writer_host = writer.map(|_| "claude-code".to_string());
            r.source_session = created.map(str::to_string);
            r
        };
        let mine = held(Status::Active, Some("aaaaaaaa-1"), Some("zzz"), "mine\n[2026-12-16] started");
        let old = held(Status::Active, None, Some("aaaaaaaa-1"), "old row of mine");
        let theirs = held(Status::Active, Some("bbbbbbbb-2"), Some("aaaaaaaa-1"), "theirs now");
        let todo = held(Status::Todo, Some("aaaaaaaa-1"), None, "not started");
        let closed = held(Status::Close, Some("aaaaaaaa-1"), None, "done");
        let nobody = held(Status::Active, None, None, "the page's");
        state.episodic.insert(&[mine.clone(), old.clone(), theirs, todo.clone(), closed, nobody]).await.unwrap();

        let said = get(&state, json!({ "held_by": "aaaaaaaa-1" })).await;
        let mut got = ids(&said);
        got.sort();
        let mut want = vec![mine.id.clone(), old.id.clone()];
        want.sort();
        assert_eq!(got, want);
        assert_eq!(said["total"], 2);
        let reminder = said["reminder"].as_str().unwrap();
        assert!(reminder.contains(&format!("- {} mine", mine.id)), "{reminder}");
        assert!(reminder.contains("status=close") && reminder.contains("waiting"), "{reminder}");

        // Nothing held: no list; the next todo to take, in the recall's words.
        let none = get(&state, json!({ "held_by": "cccccccc-3" })).await;
        assert_eq!(none["total"], 0);
        assert_eq!(none["next"], todo.id.as_str());
        assert_eq!(none["reminder"], reminders::next_todo_line(&todo.id, "not started"));
        // A blank session is no filter at all.
        assert_eq!(get(&state, json!({ "held_by": "  " })).await["total"], 5);
    }

    #[test]
    fn a_todo_is_named_by_its_summary_else_its_first_twenty_characters() {
        let mut row = task("renew the passport before the trip\n[2026-12-11] due", Status::Todo, 1);
        assert_eq!(todo_label(&row), "renew the passport b…");
        row.content = "short one\n[2026-12-11] x".into();
        assert_eq!(todo_label(&row), "short one");
        row.summary = Some("Passport renewal".into());
        assert_eq!(todo_label(&row), "Passport renewal");
    }

    #[test]
    fn the_trailers_a_commit_message_names() {
        let msg = "fix the hives\n\nbody says Task: later\n\nTask: abcdefghij\ntask: KLMNOPQRST CLOSE\nTask: abcdefghij close\nTask: short\nTask: uvwxyz0123 done\n  Task:   0123456789  ";
        assert_eq!(
            trailers(msg),
            [("abcdefghij".to_string(), true), ("KLMNOPQRST".to_string(), true), ("0123456789".to_string(), false)]
        );
        assert!(trailers("no trailers here\nTasks: abcdefghij").is_empty());
    }

    async fn commit(state: &Arc<Memory>, message: &str, sha: &str) -> Value {
        state
            .call(&crate::Who::Owner, "task_commit", json!({ "message": message, "sha": sha }))
            .await
            .unwrap()
            .into_result()
            .unwrap()
    }

    /// `Task: <id>` adds the commit's line and starts a todo; `close`
    /// closes; a closed task gets the line and stays closed; the same commit
    /// twice is written once; an unknown id, another person's task and a
    /// row that is no task are left alone.
    #[tokio::test]
    async fn a_commit_advances_or_closes_the_tasks_it_names() {
        let (_dir, state) = scratch().await;
        let mut his = task("Alex's words\n[2026-12-10] opened", Status::Todo, 5);
        his.origin = Origin::User;
        let to_close = task("ship it\n[2026-12-10] opened", Status::Active, 5);
        let done = task("done one", Status::Close, 5);
        let plain = task("a note", Status::None, 5);
        let mut theirs = task("their task", Status::Todo, 5);
        theirs.account_id = Some("acct-alex".into());
        state.episodic.insert(&[his.clone(), to_close.clone(), done.clone(), plain.clone(), theirs.clone()]).await.unwrap();
        let message = format!(
            "hives: move them\n\nTask: {}\nTask: {} close\nTask: {}\nTask: {}\nTask: {}\nTask: zzzzzzzzzz",
            his.id, to_close.id, done.id, plain.id, theirs.id
        );
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let said = commit(&state, &message, sha).await;
        let actions: Vec<&str> = said["tasks"].as_array().unwrap().iter().map(|t| t["action"].as_str().unwrap()).collect();
        assert_eq!(actions, ["advanced", "closed", "closed", "not_a_task", "not_found", "not_found"], "{said}");
        let now = state.episodic.get(&his.id).await.unwrap().unwrap();
        // The line is stamped with the minute; read it back rather than guess
        // it (the minute may turn between the write and this check).
        let line = now.content.lines().last().unwrap().to_owned();
        assert!(settle::log_line(&line) && line.ends_with("] commit 0123456 hives: move them") && line.len() == 18 + 1 + 31, "{line}");
        assert_eq!((now.status, now.content.clone()), (Status::Active, format!("{}\n{line}", his.content)));
        assert!(now.updated_at > his.updated_at, "a commit is a touch");
        assert_eq!(state.episodic.get(&to_close.id).await.unwrap().unwrap().status, Status::Close);
        let still = state.episodic.get(&done.id).await.unwrap().unwrap();
        assert_eq!((still.status, still.content.ends_with(&line)), (Status::Close, true));
        assert_eq!(state.episodic.get(&plain.id).await.unwrap().unwrap(), plain);
        assert_eq!(state.episodic.get(&theirs.id).await.unwrap().unwrap(), theirs);
        // The hook again after a failed or amended commit: no second line.
        let again = commit(&state, &message, sha).await;
        assert_eq!(again["tasks"][0]["action"], "already");
        assert_eq!(state.episodic.get(&his.id).await.unwrap().unwrap().content, now.content);
        let bad = state.call(&crate::Who::Owner, "task_commit", json!({"message": message, "sha": "nothex!"})).await.and_then(|r| r.into_result());
        assert!(bad.is_err());
    }

    #[tokio::test]
    async fn waiting_is_open_named_at_start_and_never_marked_untouched() {
        let (_dir, state) = scratch().await;
        let waiting = task("Try the new router\n等你：Try it\nNOW: router ready\n[2026-12-01] asked", Status::Waiting, 100);
        state.episodic.insert(std::slice::from_ref(&waiting)).await.unwrap();
        let listed = get(&state, json!({})).await;
        assert_eq!(ids(&listed), [waiting.id.clone()]);
        assert!(listed["tasks"][0].get("untouched_days").is_none());
        assert_eq!(listed["tasks"][0]["waiting_for"], "Try it");
        assert_eq!(listed["tasks"][0]["next"], "NOW: router ready");
        let home = scope::home().to_string_lossy().to_string();
        let start = state.call(&crate::Who::Owner, "session_start", json!({"cwd": home, "root": home})).await.unwrap().into_result().unwrap();
        assert!(start["open_block"].as_str().unwrap().contains("Waiting for the person: Try the new router — asks: Try it"));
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

    /// The wall counts what it is given: 100 stood as "done this week" for good (2026-12-23).
    #[tokio::test]
    async fn a_busy_weeks_closed_tasks_are_all_listed_when_asked() {
        let (_dir, state) = scratch().await;
        let done: Vec<Row> = (0..130).map(|i| task(&format!("Job {i}"), Status::Close, 0)).collect();
        state.episodic.insert(&done).await.unwrap();
        let out = get(&state, json!({ "task_status": "close", "count": 1000 })).await;
        assert_eq!(out["tasks"].as_array().unwrap().len(), 130);
        assert!(out.get("more").is_none());
    }

    #[tokio::test]
    async fn every_project_s_tasks_are_listed_at_home() {
        let (_dir, state) = scratch().await;
        let mine = task("about the person", Status::Todo, 0);
        let mut filed = task("in a project", Status::Todo, 1);
        filed.scope = Some("/w/proj".into());
        state.episodic.insert(&[mine, filed]).await.unwrap();
        let home = scope::home().to_string_lossy().to_string();
        assert_eq!(get(&state, json!({ "scope_root": home })).await["total"], 2);
    }

    #[tokio::test]
    async fn a_session_is_told_its_project_s_tasks_and_task_get_lists_them_all() {
        let (_dir, state) = scratch().await;
        let person = task("the person's own", Status::Todo, 1);
        let mut elsewhere = task("elsewhere", Status::Active, 0);
        elsewhere.scope = Some("/w/other".into());
        let elsewhere_id = elsewhere.id.clone();
        let mut there = task("there", Status::Active, 2);
        there.scope = Some("/w/proj/sub".into());
        state.episodic.insert(&[person.clone(), elsewhere, there.clone()]).await.unwrap();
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
        // The project's own task first; then the rest, active first.
        assert_eq!(ids(&listed), [there.id.clone(), elsewhere_id.clone(), person.id.clone()]);
        assert_eq!(shown, [there.id.clone()]);
        assert!(start["open_block"].as_str().unwrap().ends_with(&reminders::open_elsewhere(2)));
    }

    /// Hanli 2026-12-23: a session in another project was sent to do Linggen's.
    #[tokio::test]
    async fn a_session_is_sent_to_no_other_project_s_todo() {
        let (_dir, state) = scratch().await;
        let mut suite = task("ship the suite", Status::Todo, 1);
        suite.scope = Some("/w/suite".into());
        state.episodic.insert(std::slice::from_ref(&suite)).await.unwrap();
        let stop = |root: &str| get(&state, json!({ "held_by": "nobody-1", "scope_root": root }));
        let other = stop("/w/doc").await;
        assert!(other.get("next").is_none() && other.get("reminder").is_none(), "{other}");
        let recall = state
            .call(&crate::Who::Owner, "recall", json!({ "query": "ok", "scope_root": "/w/doc" }))
            .await.unwrap().into_result().unwrap();
        assert_eq!(recall["block"], "");
        // In the project, and in a folder of it, it is the next one.
        assert_eq!(stop("/w/suite").await["next"], suite.id.as_str());
        assert_eq!(stop("/w/suite/app").await["next"], suite.id.as_str());
    }

    #[test]
    fn a_task_is_at_hand_in_its_project_and_a_folderless_one_outside_any() {
        let home = Path::new("/Users/alex");
        let at = |scope: Option<&str>, root: Option<&str>| {
            let mut r = task("t", Status::Todo, 0);
            r.scope = scope.map(str::to_string);
            at_hand(&r, root, home)
        };
        let app = Some("/Users/alex/w/suite/app");
        assert!(at(app, app) && at(Some("/Users/alex/w/suite/app/ui"), app));
        assert!(at(Some("/Users/alex/w/suite"), app), "the folder that holds it");
        assert!(!at(Some("/Users/alex/w"), app), "right under home holds every project");
        assert!(!at(Some("/Users/alex/w/doc"), app) && !at(Some("/Users/alex/w/suite/ap"), app));
        assert!(!at(None, app));
        // At home, or with no folder said, all of them.
        assert!(at(None, Some("/Users/alex")) && at(app, Some("/Users/alex")) && at(app, None));
    }

    // ── expiry: an active task untouched 2 h goes back to todo ──────────────

    /// A short-term task last written `minutes` ago by `session`.
    fn written(content: &str, status: Status, minutes: i64, session: &str) -> Row {
        let mut r = task(content, status, 0);
        r.updated_at = Some(Utc::now() - chrono::Duration::minutes(minutes));
        r.writer_host = Some("claude-code".into());
        r.writer_session = Some(session.into());
        r
    }

    async fn stored(state: &Arc<Memory>, id: &str) -> Row {
        state.episodic.get(id).await.unwrap().unwrap()
    }

    fn by(mut args: Value, session: &str) -> Value {
        args["writer_host"] = json!("claude-code");
        args["writer_session"] = json!(session);
        args
    }

    async fn update(state: &Arc<Memory>, args: Value) -> Result<Value, MemError> {
        state.call(&crate::Who::Owner, "update", args).await?.into_result()
    }

    /// The rule: 121 minutes goes back to todo with a stamped line and the
    /// same last writer; 119 stays; todo, waiting and close are not touched.
    #[tokio::test]
    async fn an_active_task_untouched_over_two_hours_goes_back_to_todo() {
        let (_dir, state) = scratch().await;
        let stale = written("Stale\n[2026-12-15 09:00] opened", Status::Active, 121, "s-old");
        let fresh = written("Fresh", Status::Active, 119, "s-old");
        let todo = written("Todo", Status::Todo, 500, "s-old");
        let waiting = written("Waiting\n等你: a word", Status::Waiting, 500, "s-old");
        let done = written("Done", Status::Close, 500, "s-old");
        state.episodic.insert(&[stale.clone(), fresh.clone(), todo.clone(), waiting.clone(), done.clone()]).await.unwrap();

        assert_eq!(expire_untouched(&state).await, 1);

        let moved = stored(&state, &stale.id).await;
        assert_eq!(moved.status, Status::Todo);
        let line = moved.content.lines().last().unwrap();
        assert!(settle::log_line(line) && line.ends_with("] untouched 2 h, back to todo") && line.len() == 18 + 1 + 27, "{line}");
        assert!(moved.content.starts_with(&stale.content));
        assert_eq!(moved.last_writer(), Some((Some("claude-code"), "s-old")), "the last writer stays");
        assert!(moved.updated_at > stale.updated_at);
        for (kept, row) in [("fresh", &fresh), ("todo", &todo), ("waiting", &waiting), ("done", &done)] {
            assert_eq!(&stored(&state, &row.id).await, row, "{kept} is not touched");
        }
        // Once moved, a second pass has nothing to do.
        assert_eq!(expire_untouched(&state).await, 0);
    }

    /// The old holder takes the task back by writing its next line; another
    /// session may claim the todo first, and then the old holder is refused.
    #[tokio::test]
    async fn the_old_holder_takes_it_back_and_another_session_may_claim_it() {
        let (_dir, state) = scratch().await;
        let back = written("Back\n[2026-12-15 09:00] opened", Status::Active, 130, "s-old");
        let taken = written("Taken\n[2026-12-15 09:00] opened", Status::Active, 130, "s-old");
        state.episodic.insert(&[back.clone(), taken.clone()]).await.unwrap();
        assert_eq!(expire_untouched(&state).await, 2);

        update(&state, by(json!({"id": back.id, "status": "active", "log_line": "still on it"}), "s-old")).await.unwrap();
        let now = stored(&state, &back.id).await;
        assert_eq!((now.status, now.last_writer()), (Status::Active, Some((Some("claude-code"), "s-old"))));
        assert_eq!(expire_untouched(&state).await, 0, "a line is a touch");

        update(&state, by(json!({"id": taken.id, "status": "active"}), "s-new")).await.unwrap();
        assert_eq!(stored(&state, &taken.id).await.last_writer(), Some((Some("claude-code"), "s-new")));
        let refused = update(&state, by(json!({"id": taken.id, "log_line": "late"}), "s-old")).await.unwrap_err().message;
        assert!(refused.contains("NOT YOURS"), "{refused}");
    }

    /// Every task read goes through the pass: `task_get` shows the lapsed
    /// one as todo, of any account.
    #[tokio::test]
    async fn a_task_read_expires_first() {
        let (_dir, state) = scratch().await;
        let stale = written("Stale", Status::Active, 180, "s-old");
        let mut theirs = written("Theirs", Status::Active, 180, "s-other");
        theirs.account_id = Some("acct-alex".into());
        state.episodic.insert(&[stale.clone(), theirs.clone()]).await.unwrap();
        let listed = get(&state, json!({})).await;
        assert_eq!(listed["tasks"][0]["status"], "todo", "{listed}");
        assert_eq!(stored(&state, &theirs.id).await.status, Status::Todo, "another account's task lapses too");
    }

    async fn brief_call(state: &Arc<Memory>, who: &crate::Who, args: Value) -> Value {
        state.call(who, "task_brief", args).await.unwrap().into_result().unwrap()
    }

    /// A machine signed in to `u-home`, and `u-b`'s phone beside it.
    fn two_accounts(state: &Arc<Memory>) -> crate::Who {
        use crate::call::{Home, Machine, Person};
        state.set_machine(Arc::new(|| Machine {
            signed_in: Some(Person { id: "u-home".into(), name: None }),
            home: Home::Account("u-home".into()),
        }));
        crate::Who::Person(Person { id: "u-b".into(), name: None })
    }

    #[tokio::test]
    async fn the_default_brief_is_in_the_persons_language() {
        for (tag, want) in [("zh-Hans", DEFAULT_BRIEF_ZH), ("zh-Hant", DEFAULT_BRIEF_ZH), ("en", DEFAULT_BRIEF_EN), ("fr", DEFAULT_BRIEF_EN)] {
            let (_dir, state) = scratch().await;
            state.set_language(std::sync::Arc::new(move || tag.to_string()));
            let read = get(&state, json!({ "brief": true })).await;
            assert_eq!((read["brief"].as_str(), read["brief_is_default"].as_bool()), (Some(want), Some(true)), "{tag}");
        }
    }

    #[tokio::test]
    async fn the_brief_is_the_default_until_an_account_saves_its_own() {
        let (_dir, state) = scratch().await;
        let owner = crate::Who::Owner;
        let first = get(&state, json!({ "brief": true })).await;
        assert_eq!(first["brief"], DEFAULT_BRIEF_EN, "{first}");
        assert_eq!(first["brief_is_default"], true);
        assert_eq!(first.as_object().unwrap().keys().next().unwrap(), "brief", "the brief comes first: {first}");

        let saved = brief_call(&state, &owner, json!({ "text": "  Run the wall.  " })).await;
        assert_eq!((saved["brief"].as_str(), saved["brief_is_default"].as_bool()), (Some("Run the wall."), Some(false)));
        let read = get(&state, json!({ "brief": true })).await;
        assert_eq!(read["brief"], "Run the wall.");

        let cleared = brief_call(&state, &owner, json!({ "text": "   " })).await;
        assert_eq!((cleared["brief"].as_str(), cleared["brief_is_default"].as_bool()), (Some(DEFAULT_BRIEF_EN), Some(true)));
        let long = "x".repeat(BRIEF_CHARS + 1);
        let refused = state.call(&owner, "task_brief", json!({ "text": long })).await.unwrap_err();
        assert!(refused.message.contains("at most"), "{}", refused.message);
    }

    /// Without `brief` the answer is what it was: no brief key at all.
    #[tokio::test]
    async fn task_get_without_brief_is_unchanged() {
        let (_dir, state) = scratch().await;
        state.episodic.insert(&[task("one", Status::Todo, 1)]).await.unwrap();
        brief_call(&state, &crate::Who::Owner, json!({ "text": "mine" })).await;
        let plain = get(&state, json!({})).await;
        let keys: Vec<&str> = plain.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["total", "tasks"], "{plain}");
    }

    /// All data follows the account: one account's brief is never read or
    /// written by another, and the home account keeps one slot signed in or out.
    #[tokio::test]
    async fn an_accounts_brief_is_its_own() {
        let (_dir, state) = scratch().await;
        let b = two_accounts(&state);
        let home = crate::Who::Owner;
        brief_call(&state, &home, json!({ "text": "home's words" })).await;
        let theirs = state.call(&b, "tasks", json!({ "brief": true })).await.unwrap().into_result().unwrap();
        assert_eq!((theirs["brief"].as_str(), theirs["brief_is_default"].as_bool()), (Some(DEFAULT_BRIEF_EN), Some(true)), "{theirs}");
        brief_call(&state, &b, json!({ "text": "b's words" })).await;
        let again = state.call(&home, "tasks", json!({ "brief": true })).await.unwrap().into_result().unwrap();
        assert_eq!(again["brief"], "home's words");
        let theirs = state.call(&b, "tasks", json!({ "brief": true })).await.unwrap().into_result().unwrap();
        assert_eq!(theirs["brief"], "b's words");
        // The home account signed out (its machine still knows whose it is): the same slot.
        state.set_machine(Arc::new(|| crate::call::Machine {
            signed_in: None,
            home: crate::call::Home::Account("u-home".into()),
        }));
        let signed_out = state.call(&home, "tasks", json!({ "brief": true })).await.unwrap().into_result().unwrap();
        assert_eq!(signed_out["brief"], "home's words");
    }

    // ---- the locks: the words are held once, and a command never copies them ----

    fn repo_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// Every text file under `dir`, skipping build output and dependencies.
    fn files_under(dir: &Path, out: &mut Vec<(std::path::PathBuf, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            if path.is_dir() {
                if !["target", "node_modules", "dist", ".git"].contains(&name.to_string_lossy().as_ref()) {
                    files_under(&path, out);
                }
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                out.push((path, text));
            }
        }
    }

    /// A piece of the default taken from the constant itself, so this test
    /// is not a second copy of the words.
    fn fragment() -> String {
        DEFAULT_BRIEF_ZH.chars().skip(8).take(12).collect()
    }

    /// The default brief is written in one source file. A page, a command
    /// or a second constant that holds it would drift from the one a person
    /// edits on the wall.
    #[test]
    fn the_default_brief_is_written_in_one_file() {
        let mut found = Vec::new();
        for dir in ["crates", "src", "ui/src", "plugins", "doc", "skills"] {
            let mut files = Vec::new();
            files_under(&repo_root().join(dir), &mut files);
            let want = fragment();
            found.extend(files.into_iter().filter(|(_, text)| text.contains(&want)).map(|(p, _)| p));
        }
        let names: Vec<String> = found.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["tasks.rs"], "the default brief is held in more than one file: {found:?}");
    }

    /// A command that mentions the task wall only says: ask `task_get` with
    /// `brief` and act on it. It carries none of the words.
    #[test]
    fn a_taskwall_command_asks_task_get_for_the_brief() {
        let mut files = Vec::new();
        files_under(&repo_root().join("plugins"), &mut files);
        let commands: Vec<_> = files
            .into_iter()
            .filter(|(p, text)| {
                p.components().any(|c| c.as_os_str() == "commands") && text.to_lowercase().contains("taskwall")
            })
            .collect();
        assert!(!commands.is_empty(), "no plugin command names taskwall");
        let required = [
            "plugins/linggen/skills/linggen/SKILL.md",
            "plugins/linggen/.antigravity-plugin/workflows/taskwall.md",
        ];
        let mut commands = commands;
        for name in required {
            let path = repo_root().join(name);
            let text = std::fs::read_to_string(&path).expect("taskwall host file missing");
            let text = if name.ends_with("SKILL.md") {
                text.split("### Task wall manager (taskwall)").nth(1)
                    .and_then(|section| section.split("\n### ").next())
                    .expect("taskwall skill section missing").to_owned()
            } else {
                text
            };
            commands.push((path, text));
        }
        for (path, text) in commands {
            assert!(text.contains("task_get") && text.contains("brief"), "{path:?} does not ask task_get for the brief");
            assert!(!text.contains(&fragment()), "{path:?} carries a copy of the brief");
        }
    }

    // ── The start line ──────────────────────────────────────────────────

    #[test]
    fn a_start_line_parses_a_date_and_or_ids_with_either_colon() {
        let at = |c: &str| start_of(c).unwrap();
        let day = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        assert_eq!(at("T\n开始: 2026-12-20"), Start { value: "2026-12-20".into(), date: Some(day), ids: vec![] });
        assert_eq!(at("T\n开始：等 vljrYDeHfM").ids, ["vljrYDeHfM"]);
        assert_eq!(at("T\n- 开始: 等 vljrYDeHfM, jqu05YqJdL").ids, ["vljrYDeHfM", "jqu05YqJdL"]);
        assert_eq!(at("T\n开始: 等vljrYDeHfM、jqu05YqJdL，2026-12-20").ids.len(), 2);
        let mixed = at("T\nwhat holds\n开始: 2026-12-20 等 vljrYDeHfM\n[2026-12-17 10:00] opened");
        assert_eq!((mixed.date, mixed.ids), (Some(day), vec!["vljrYDeHfM".to_string()]));
        // The title line is not a start line; a junk line is no condition.
        assert!(start_of("开始: 2026-12-20").is_none());
        assert!(start_of("T\n开始: soon").is_none());
        for junk in ["", "  ", "soon", "2026-13-40", "2026-12-20 2026-12-21", "short id", "等"] {
            assert!(parse_start(junk).is_err(), "{junk:?}");
        }
        // The line is no part of what holds now.
        assert_eq!(next_line(&task("T\n开始: 2026-12-20\nthe real next step", Status::Todo, 0)).as_deref(), Some("the real next step"));
    }

    #[test]
    fn a_start_is_met_when_its_day_has_come_and_what_it_awaits_is_not_open() {
        let day = |d| NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let open = task("Release", Status::Active, 0);
        let waiting = task("Ask\n等你: x", Status::Waiting, 0);
        let done = task("Done", Status::Close, 0);
        let rows: HashMap<String, Row> =
            [&open, &waiting, &done].iter().map(|r| (r.id.clone(), (*r).clone())).collect();
        let start = |text: String| parse_start(&text).unwrap();
        // Dates.
        assert!(!settle::start_met(&start("2026-12-20".into()), day(19), &rows));
        assert!(settle::start_met(&start("2026-12-20".into()), day(20), &rows));
        assert!(settle::start_met(&start("2026-12-20".into()), day(21), &rows));
        // Tasks: open (any open status) holds it; closed or gone releases it.
        assert!(!settle::start_met(&start(format!("等 {}", open.id)), day(1), &rows));
        assert!(!settle::start_met(&start(format!("等 {}", waiting.id)), day(1), &rows));
        assert!(settle::start_met(&start(format!("等 {}", done.id)), day(1), &rows));
        assert!(settle::start_met(&start("等 GoneGone01".into()), day(1), &rows));
        // Both must hold.
        assert!(!settle::start_met(&start(format!("2026-12-20 等 {}", done.id)), day(19), &rows));
        assert!(!settle::start_met(&start(format!("2026-12-20 等 {}", open.id)), day(21), &rows));
    }

    /// The next todo skips one that cannot start; the recall's line and the
    /// Stop hook's both come from here. `task_get` says why: `starts`, `ready`.
    #[tokio::test]
    async fn the_next_todo_skips_one_whose_start_is_not_met_and_task_get_says_so() {
        let (_dir, state) = scratch().await;
        let release = task("Ship the release", Status::Active, 1);
        // Decided in this order; the oldest that can start is the next.
        let decided = |mut r: Row, days: i64| { r.created_at = Utc::now() - chrono::Duration::days(days); r };
        let later = decided(task("Later\n开始: 2999-01-01", Status::Todo, 0), 4);
        let after = decided(task(&format!("After\n开始: 等 {}", release.id), Status::Todo, 1), 3);
        let free = decided(task("Free to take", Status::Todo, 9), 2);
        let past = decided(task("Past start\n开始: 2000-01-01", Status::Todo, 20), 1);
        state.episodic.insert(&[release.clone(), later.clone(), after.clone(), free.clone(), past.clone()]).await.unwrap();

        let open = open_tasks(&state, AccountScope::Any, None).await.unwrap();
        let next = next_todo(&state, &AccountScope::Any, &open, None).await.unwrap().unwrap();
        assert_eq!(next.id, free.id, "got {:?}", title(next));
        let listed = get(&state, json!({})).await;
        let card = |id: &str| listed["tasks"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap().clone();
        assert_eq!((card(&later.id)["ready"].clone(), card(&later.id)["starts"].clone()), (json!(false), json!("2999-01-01")));
        assert_eq!(card(&after.id)["ready"], false);
        assert_eq!(card(&after.id)["starts"], format!("等 {}", release.id));
        assert_eq!(card(&past.id)["ready"], true);
        assert!(card(&free.id).get("ready").is_none() && card(&free.id).get("starts").is_none());
        // The held_by fallback names the same one.
        let none = get(&state, json!({ "held_by": "nobody-1" })).await;
        assert_eq!(none["next"], free.id.as_str());

        // Once what it awaits is closed, it is the next one (decided before `free`).
        state.episodic.update(&release.id, &MemoryPatch { status: Some(Status::Close), ..Default::default() }).await.unwrap();
        let open = open_tasks(&state, AccountScope::Any, None).await.unwrap();
        assert_eq!(next_todo(&state, &AccountScope::Any, &open, None).await.unwrap().unwrap().id, after.id);
    }

    fn ymd(day: &str) -> NaiveDate {
        date(day).unwrap()
    }

    #[test]
    fn a_day_line_is_one_date_and_no_part_of_what_holds_now() {
        assert_eq!(day_of("Dentist\n日子: 2026-12-30"), Some(ymd("2026-12-30")));
        assert_eq!(day_of("Dentist\n- 日子：2026-12-30\nbring the card"), Some(ymd("2026-12-30")));
        for none in ["日子: 2026-12-30", "T\n日子: soon", "T\n日子: 2026-12-30 09:00", "T\n开始: 2026-12-30"] {
            assert_eq!(day_of(none), None, "{none}");
        }
        assert_eq!(next_line(&task("Dentist\n日子: 2026-12-30\nbring the card", Status::Todo, 0)).as_deref(), Some("bring the card"));
    }

    /// Refused as a bad 开始 line is, by the same check; `task_get` says the day.
    #[tokio::test]
    async fn the_store_refuses_a_day_line_that_is_no_date() {
        let (_dir, state) = scratch().await;
        let add = |text: &str| {
            let args = json!({ "content": format!("Dentist\n{text}\n[2026-12-17 10:00] opened"), "status": "todo", "episodic": true });
            let state = state.clone();
            async move { state.call(&crate::Who::Owner, "add", args).await?.into_result() }
        };
        for bad in ["日子:", "日子: Wednesday", "日子: 2026-12-30 2026-12-31"] {
            let e = add(bad).await.unwrap_err();
            assert!(e.message.contains("日子"), "{bad}: {}", e.message);
        }
        add("日子：2026-12-30").await.unwrap();
        assert_eq!(get(&state, json!({})).await["tasks"][0]["day"], "2026-12-30");
    }

    /// The tasks whose day is that day, the next, or past, whatever their
    /// folder: at the day's first ask alone, and again the next day.
    #[tokio::test]
    async fn a_day_near_is_said_once_a_day() {
        let (_dir, state) = scratch().await;
        let on = |name: &str, day: &str, status| task(&format!("{name}\n日子: {day}"), status, 0);
        let past = on("past", "2026-12-20", Status::Todo);
        let today = on("today", "2026-12-23", Status::Waiting);
        let mut tomorrow = on("tomorrow", "2026-12-24", Status::Active);
        tomorrow.scope = Some("/w/proj".into());
        let later = on("later", "2026-12-25", Status::Todo);
        let done = on("done", "2026-12-23", Status::Close);
        let mut theirs = on("theirs", "2026-12-23", Status::Todo);
        theirs.account_id = Some("acct-alex".into());
        let undated = task("undated", Status::Todo, 0);
        state.episodic.insert(&[past, today, tomorrow, later, done, theirs, undated]).await.unwrap();
        let said = async |state: &Arc<Memory>, whose: AccountScope, day: &str| -> Vec<String> {
            near(state, &whose, ymd(day)).await.unwrap().0.iter().map(title).collect()
        };
        let home = || AccountScope::Home(None);
        assert_eq!(said(&state, home(), "2026-12-23").await, ["today", "tomorrow", "past"]);
        // Her reply never came: said again, until it did.
        assert_eq!(said(&state, home(), "2026-12-23").await, ["today", "tomorrow", "past"]);
        near_told(&state, &home(), ymd("2026-12-23")).await.unwrap();
        assert!(said(&state, home(), "2026-12-23").await.is_empty(), "once a day");
        // Another account's own day is its own.
        assert_eq!(said(&state, AccountScope::Id("acct-alex".into()), "2026-12-23").await, ["theirs"]);
        assert_eq!(said(&state, home(), "2026-12-24").await, ["tomorrow", "today", "later", "past"]);
        assert!(said(&state, AccountScope::Any, "2026-12-25").await.is_empty(), "no person's");
    }

    /// The folder is said, never guessed: a task written with a cwd and no
    /// scope has none, and the answer says so and names the folder.
    #[tokio::test]
    async fn a_task_takes_no_folder_it_was_not_given_and_the_answer_says_so() {
        let (_dir, state) = scratch().await;
        let here = std::env::current_dir().unwrap().to_string_lossy().to_string();
        let add = async |mut args: Value| {
            (args["cwd"], args["root"]) = (json!(here), json!(here));
            state.call(&crate::Who::Owner, "add", args).await.unwrap().into_result().unwrap()
        };
        let errand = add(json!({ "content": "Buy a present\n[2026-12-17 10:00] opened", "status": "todo" })).await;
        assert!(errand["fact"]["scope"].is_null(), "{errand}");
        assert_eq!(errand["folder"], reminders::no_folder(&here));
        let work = add(json!({ "content": "Fix the build\n[2026-12-17 10:00] opened", "status": "todo", "scope": here })).await;
        assert_eq!((work["fact"]["scope"].as_str(), work.get("folder")), (Some(here.as_str()), None));
        // Any other row is still about where it was written.
        let note = add(json!({ "content": "The build needs clang" })).await;
        assert_eq!((note["fact"]["scope"].as_str(), note.get("folder")), (Some(here.as_str()), None));
        // A rewrite keeps the folder of the task it replaces.
        let again = add(json!({ "content": "Fix the build again\n[2026-12-17 11:00] still red", "status": "todo", "replace_ids": [work["fact"]["id"]] })).await;
        assert_eq!((again["fact"]["scope"].as_str(), again.get("folder")), (Some(here.as_str()), None));
    }

    /// The store refuses a start line that is no date or ids of rows the
    /// writer sees, empty or not; a line the row had is left alone.
    #[tokio::test]
    async fn the_store_refuses_a_start_line_that_names_nothing_real() {
        let (_dir, state) = scratch().await;
        let add = |text: &str| {
            let state = state.clone();
            let args = json!({ "content": format!("Title\n{text}\n[2026-12-17 10:00] opened"), "status": "todo", "episodic": true });
            async move { state.call(&crate::Who::Owner, "add", args).await?.into_result() }
        };
        let release = task("Ship the release", Status::Active, 1);
        state.episodic.insert(&[release.clone()]).await.unwrap();

        for bad in ["开始:", "开始: soon", "开始: 2026-12-20 2026-12-21", "开始: 等 GoneGone01"] {
            let e = add(bad).await.unwrap_err();
            assert!(e.message.contains("开始"), "{bad}: {}", e.message);
        }
        let added = add(&format!("开始：2026-12-20 等 {}", release.id)).await.unwrap();
        let id = added["fact"]["id"].as_str().unwrap().to_string();
        // An ordinary row (no status) may say 开始 in its own words.
        state.call(&crate::Who::Owner, "add", json!({ "content": "Note\n开始: whenever", "episodic": true })).await.unwrap();
        // Closing it later is never refused for its line; a new bad line is.
        let e = update(&state, json!({ "id": id, "content": format!("Title\n开始: nonsense\n[2026-12-17 10:00] opened\n[2026-12-17 11:00] edit") })).await.unwrap_err();
        assert!(e.message.contains("开始"), "{}", e.message);
        update(&state, json!({ "id": id, "status": "close", "log_line": "done" })).await.unwrap();
    }
}
