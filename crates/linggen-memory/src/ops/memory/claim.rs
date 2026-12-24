//! A task another session has `active` is not this session's: the one place
//! that decides it (`doc/memory-spec.md` § Decided 2026-12-11: tasks, the
//! Claim bullet). Every write that changes a row that exists asks
//! [`check`] before it writes, and stamps its identity with [`stamp`] or
//! [`LastWriter`] after it passes: `update`, `add` (the rows it replaces
//! and the row it merges into), `delete`, and a commit naming a task
//! (`ops::tasks`). `claim::tests::every_write_that_changes_a_row_asks_the_claim`
//! fails when one of them stops.
//!
//! - **Who is writing** is the call's host-filled `writer_host` and
//!   `writer_session` (the engine's and the plugin hooks' stamp, which a
//!   model's own value never survives; for a host with no hook, the MCP
//!   door's stamp from its MCP session or, where its protocol has none, its
//!   client name, `src/server/mcp/session.rs`),
//!   never a model's words.
//! - **Refused**: a write to a row whose status is `active` whose last
//!   writer ([`Row::last_writer`]) is another session. The message names
//!   the holder and how long ago the row was last written.
//! - **The person goes on in another chat** (2026-12-24): the claim stands
//!   between two agents at work at once, never between the person and what
//!   they began a chat ago. The host says so ([`Memory::goes_on`]): the writer
//!   is a chat the person talks in, and nothing runs in the holder's session.
//!   A holder the host does not know (Claude Code, another machine) holds.
//! - **Passes**: the same session; a write with no session (the person's
//!   page, a bare CLI), which also leaves the last writer as it was; the
//!   nightly dream (`dream`), which does not become the last writer; and a
//!   row that is not `active` — so setting a `todo` or `waiting` task
//!   `active` is the claim, and the claimer is its last writer.
//! - **Lapses**: an `active` task nobody has written to for two hours goes
//!   back to `todo` by itself (`ops::tasks::expire_untouched`, which names
//!   no writer, so the last writer stays and can take it back); the claim
//!   protects a living session's task, not a dead one's.
//! - **Not atomic**: the check reads the row, then the write follows; two
//!   sessions writing the same row within one request can both pass.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::Memory as Row;
use crate::memory::{LastWriter, MemoryPatch, Status};
use chrono::{DateTime, Utc};
use super::dto::WriterDTO;

/// The caller of one write, as the claim sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Writer {
    /// `None` = no session: the person's page, a bare CLI, or the dream.
    session: Option<LastWriter>,
    dream: bool,
}

impl Writer {
    /// The caller of a request, `dream` being the request's own flag: the
    /// dream takes no hold and meets none, so its identity is dropped here.
    pub(crate) fn of(dto: &WriterDTO, dream: bool) -> Self {
        let named = |v: &Option<String>| v.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let session = named(&dto.writer_session)
            .filter(|_| !dream)
            .map(|session| LastWriter { host: named(&dto.writer_host), session });
        Self { session, dream }
    }

    /// No session, no dream: the writer the page and the tests use.
    #[cfg(test)]
    pub(crate) fn nobody() -> Self {
        Self::default()
    }

    /// The identity a row keeps when this write changes it; `None` when the
    /// write has no session (the last writer then stays as it was).
    pub(crate) fn last_writer(&self) -> Option<LastWriter> {
        self.session.clone()
    }
}

/// Refuse the write when it changes one of `rows` that another session has
/// `active`, unless the person `goes_on` with it (writer, holder). `now` is
/// the clock the age in the message reads.
fn check(
    rows: &[Row],
    who: &Writer,
    now: DateTime<Utc>,
    goes_on: impl Fn(&str, &str) -> bool,
) -> Result<(), MemError> {
    for row in rows.iter().filter(|r| r.status == Status::Active) {
        let Some((host, session)) = row.last_writer() else {
            continue;
        };
        let Some(me) = who.session.as_ref().filter(|me| me.session != session) else {
            continue;
        };
        if !goes_on(&me.session, session) {
            return Err(MemError::bad_request(refusal(row, host, session, now)));
        }
    }
    Ok(())
}

/// [`check`] with the clock of the call and the host's word.
pub(crate) fn check_now(state: &Memory, rows: &[Row], who: &Writer) -> Result<(), MemError> {
    check(rows, who, Utc::now(), |me, holder| state.goes_on(me, holder))
}

/// `session` holds `row`: the row is `active` and `session` wrote it last.
/// The same reading as [`check`], seen from the holder's side (a host
/// reminds a stopping session of what it holds).
pub(crate) fn holds(row: &Row, session: &str) -> bool {
    row.status == Status::Active && row.last_writer().is_some_and(|(_, held)| held == session)
}

/// The patch part of a write by `who`: its identity as the row's last writer.
pub(crate) fn stamp(patch: &mut MemoryPatch, who: &Writer) {
    patch.writer = who.last_writer();
}

/// A new row, or the row a write merges into, written by `who`.
pub(crate) fn stamp_row(row: &mut Row, who: &Writer) {
    if let Some(last) = who.last_writer() {
        row.writer_host = last.host;
        row.writer_session = Some(last.session);
    }
}

/// How a session reads in a message: its host and its first eight characters;
/// the host alone when that is all the writer is known by (`cursor`,
/// `cursor@<device>`: the MCP door's writer for a host whose protocol has no
/// session, `src/server/mcp/session.rs`).
pub(crate) fn short(host: Option<&str>, session: &str) -> String {
    if let Some(host) = host.filter(|h| session.split('@').next() == Some(h)) {
        return host.to_string();
    }
    let session: String = session.chars().take(8).collect();
    match host {
        Some(host) => format!("{host} session {session}"),
        None => format!("session {session}"),
    }
}

/// How long ago, in one short phrase: `just now`, `12 min ago`, `3 h ago`,
/// `2 d ago`.
pub(crate) fn age(then: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (now - then).num_minutes().max(0);
    match minutes {
        0 => "just now".to_string(),
        1..=59 => format!("{minutes} min ago"),
        60..=1439 => format!("{} h ago", minutes / 60),
        _ => format!("{} d ago", minutes / 1440),
    }
}

fn refusal(row: &Row, host: Option<&str>, session: &str, now: DateTime<Utc>) -> String {
    let title = row.content.lines().next().unwrap_or("").chars().take(60).collect::<String>();
    format!(
        "NOT YOURS: task {id} \"{title}\" is active in {holder}, last written {age}. A task another session has active is not yours: leave it, and take a todo task instead. An active task nobody has written to for {hours} h goes back to todo by itself (or the person moves it from the board).",
        id = row.id,
        hours = super::settle::ACTIVE_FOR_HOURS,
        holder = short(host, session),
        age = age(row.activity_timestamp(), now),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin, Tier};
    use chrono::Duration;

    fn task(status: Status, created_by: Option<&str>) -> Row {
        let mut r = Row::new("Ship the claim\nmore", MemoryType::Decision, Origin::Agent);
        r.tier = Tier::Episodic;
        r.status = status;
        r.source_session = created_by.map(str::to_string);
        r.host = created_by.map(|_| "claude-code".to_string());
        r
    }

    fn who(session: &str) -> Writer {
        Writer::of(&WriterDTO { writer_host: Some("codex".into()), writer_session: Some(session.into()) }, false)
    }

    /// The whole table of who is refused: one function, so a change of the
    /// rule is one change.
    #[test]
    fn who_is_refused_on_which_row() {
        let now = Utc::now();
        let mine = task(Status::Active, Some("aaaaaaaa-1"));
        let dream = Writer::of(&WriterDTO { writer_session: Some("zzz".into()), ..Default::default() }, true);
        for (writer, pass) in [
            (who("aaaaaaaa-1"), true),   // the holder
            (who("bbbbbbbb-2"), false),  // another session
            (Writer::nobody(), true),    // the page, a bare CLI
            (dream, true),               // the nightly dream
        ] {
            assert_eq!(check(std::slice::from_ref(&mine), &writer, now, |_, _| false).is_ok(), pass, "{writer:?}");
        }
        // Not active: anyone may take or change it (the claim is todo -> active).
        for status in [Status::Todo, Status::Waiting, Status::Close, Status::None] {
            let row = task(status, Some("aaaaaaaa-1"));
            assert!(check(&[row], &who("bbbbbbbb-2"), now, |_, _| false).is_ok(), "{status:?}");
        }
        // Active but no session ever wrote it: nobody holds it.
        assert!(check(&[task(Status::Active, None)], &who("bbbbbbbb-2"), now, |_, _| false).is_ok());
    }

    #[test]
    fn the_stored_writer_beats_the_creating_session() {
        let mut row = task(Status::Active, Some("aaaaaaaa-1"));
        assert_eq!(row.last_writer(), Some((Some("claude-code"), "aaaaaaaa-1")));
        row.writer_host = Some("codex".into());
        row.writer_session = Some("bbbbbbbb-2".into());
        assert_eq!(row.last_writer(), Some((Some("codex"), "bbbbbbbb-2")));
        assert!(check(std::slice::from_ref(&row), &who("aaaaaaaa-1"), Utc::now(), |_, _| false).is_err());
    }

    #[test]
    fn the_refusal_names_the_holder_and_the_age() {
        let now = Utc::now();
        let mut row = task(Status::Active, Some("aaaaaaaa-1234"));
        row.updated_at = Some(now - Duration::minutes(125));
        let said = check(&[row], &who("bbbbbbbb-2"), now, |_, _| false).unwrap_err().message;
        assert!(said.contains("claude-code session aaaaaaaa"), "{said}");
        assert!(!said.contains("aaaaaaaa-1234"), "{said}");
        assert!(said.contains("2 h ago"), "{said}");
        assert!(said.contains("Ship the claim"), "{said}");
    }

    #[test]
    fn a_host_known_by_its_name_alone_reads_as_its_name() {
        assert_eq!(short(Some("cursor"), "cursor"), "cursor");
        assert_eq!(short(Some("cursor"), "cursor@a1b2c3d4e5"), "cursor");
        assert_eq!(short(Some("cursor"), "0123456789"), "cursor session 01234567");
        assert_eq!(short(None, "cursor"), "session cursor");
    }

    #[test]
    fn an_age_reads_in_the_largest_unit() {
        let now = Utc::now();
        for (minutes, said) in [(0, "just now"), (12, "12 min ago"), (180, "3 h ago"), (3000, "2 d ago")] {
            assert_eq!(age(now - Duration::minutes(minutes), now), said);
        }
    }

    /// No session, no hold: a write by the page or the dream leaves the last
    /// writer where it was, and a session's write takes it.
    #[test]
    fn only_a_session_becomes_the_last_writer() {
        let mut patch = MemoryPatch::default();
        stamp(&mut patch, &Writer::nobody());
        assert_eq!(patch, MemoryPatch::default());
        stamp(&mut patch, &who("bbbbbbbb-2"));
        assert_eq!(patch.writer, Some(LastWriter { host: Some("codex".into()), session: "bbbbbbbb-2".into() }));
        let mut row = task(Status::Todo, None);
        stamp_row(&mut row, &Writer::nobody());
        assert_eq!(row.writer_session, None);
        stamp_row(&mut row, &who("bbbbbbbb-2"));
        assert_eq!(row.writer_session.as_deref(), Some("bbbbbbbb-2"));
    }

    /// The lock: the ops that change a row that exists name the claim. A new
    /// way to change a row that does not fails here until it asks too.
    #[test]
    fn every_write_that_changes_a_row_asks_the_claim() {
        let ops = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ops");
        for (file, needle) in [
            ("memory/update.rs", "claim::check_now"),
            ("memory/write.rs", "claim::check_now"),
            ("memory/admin.rs", "claim::check_now"),
            ("tasks.rs", "claim::check_now"),
        ] {
            let text = std::fs::read_to_string(ops.join(file)).unwrap();
            let code = text.split("#[cfg(test)]").next().unwrap();
            assert!(code.contains(needle), "{file} no longer asks the claim");
        }
    }

    // ── the claim through the verbs ─────────────────────────────────────────

    use serde_json::{json, Value};
    use std::sync::Arc;

    async fn scratch() -> (tempfile::TempDir, Arc<Memory>) {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), "http://127.0.0.1:0".into()).await.unwrap();
        (dir, state)
    }

    async fn call(state: &Arc<Memory>, verb: &str, args: Value) -> Result<Value, MemError> {
        state.call(&crate::Who::Owner, verb, args).await?.into_result()
    }

    /// `args` as session `session` of `host` makes them.
    fn by(mut args: Value, host: &str, session: &str) -> Value {
        args["writer_host"] = json!(host);
        args["writer_session"] = json!(session);
        args
    }

    /// A short-term task written by `session` of claude-code at `status`.
    async fn put(state: &Arc<Memory>, status: Status, session: Option<&str>) -> Row {
        let mut r = Row::new("Ship the claim\n[2026-12-15] opened", MemoryType::Decision, Origin::Agent);
        r.tier = Tier::Episodic;
        r.status = status;
        r.updated_at = Some(Utc::now() - Duration::minutes(7));
        r.writer_host = session.map(|_| "claude-code".to_string());
        r.writer_session = session.map(str::to_string);
        state.episodic.insert(std::slice::from_ref(&r)).await.unwrap();
        r
    }

    async fn now(state: &Arc<Memory>, id: &str) -> Row {
        state.episodic.get(id).await.unwrap().unwrap()
    }

    /// A todo task is taken by setting it active, by anyone; the claimer is
    /// its last writer.
    #[tokio::test]
    async fn a_todo_task_is_claimed_by_setting_it_active() {
        let (_dir, state) = scratch().await;
        let task = put(&state, Status::Todo, Some("aaaaaaaa-1")).await;
        let got = call(&state, "update", by(json!({"id": task.id, "status": "active"}), "codex", "bbbbbbbb-2")).await.unwrap();
        assert_eq!(got["status"], "active");
        let row = now(&state, &task.id).await;
        assert_eq!(row.last_writer(), Some((Some("codex"), "bbbbbbbb-2")));
        assert_eq!(row.source_session, None, "the creating session keeps its meaning");
    }

    /// The table of the task's wording: another session is refused with who
    /// and how long ago; the same session, the page and the dream pass.
    #[tokio::test]
    async fn another_sessions_write_to_an_active_task_is_refused_with_who_and_age() {
        let (_dir, state) = scratch().await;
        let task = put(&state, Status::Active, Some("aaaaaaaa-1")).await;
        let refused = call(&state, "update", by(json!({"id": task.id, "status": "close"}), "codex", "bbbbbbbb-2"))
            .await
            .unwrap_err()
            .message;
        assert!(refused.contains("claude-code session aaaaaaaa") && refused.contains("7 min ago"), "{refused}");
        assert_eq!(now(&state, &task.id).await.status, Status::Active, "nothing was written");

        // The same session.
        call(&state, "update", by(json!({"id": task.id, "log_line": "one more step"}), "claude-code", "aaaaaaaa-1")).await.unwrap();
        // The person's page: no session. The last writer stays where it was.
        call(&state, "update", json!({"id": task.id, "log_line": "the person's line"})).await.unwrap();
        assert_eq!(now(&state, &task.id).await.last_writer(), Some((Some("claude-code"), "aaaaaaaa-1")));
        // The dream passes and does not take the task.
        call(&state, "update", by(json!({"id": task.id, "log_line": "a doubt", "dream": true}), "linggen", "dream-session")).await.unwrap();
        assert_eq!(now(&state, &task.id).await.last_writer(), Some((Some("claude-code"), "aaaaaaaa-1")));
        // The person moves a dead session's task back: then anyone may take it.
        call(&state, "update", json!({"id": task.id, "status": "todo", "log_line": "back to todo, the session died"})).await.unwrap();
        call(&state, "update", by(json!({"id": task.id, "status": "active"}), "codex", "bbbbbbbb-2")).await.unwrap();
        assert_eq!(now(&state, &task.id).await.last_writer(), Some((Some("codex"), "bbbbbbbb-2")));
    }

    /// The person opens a new chat and goes on with the work an earlier chat
    /// left active: the host says nothing runs there, so the write passes and
    /// the new chat holds the task. A chat still at work keeps its own, and so
    /// does a session that is not the host's.
    #[tokio::test]
    async fn the_person_goes_on_in_a_new_chat_and_a_running_one_keeps_its_task() {
        let (_dir, state) = scratch().await;
        state.set_goes_on(Arc::new(|me, holder| me == "chat-new" && holder == "chat-idle"));
        let task = put(&state, Status::Active, Some("chat-idle")).await;
        let line = |id: &str| json!({"id": id, "log_line": "sections two and three written"});
        call(&state, "update", by(line(&task.id), "linggen", "agent-run")).await.unwrap_err();
        call(&state, "update", by(line(&task.id), "linggen", "chat-new")).await.unwrap();
        let row = now(&state, &task.id).await;
        assert_eq!((row.last_writer(), row.status), (Some((Some("linggen"), "chat-new")), Status::Active));
        let busy = put(&state, Status::Active, Some("chat-busy")).await;
        let refused = call(&state, "update", by(line(&busy.id), "linggen", "chat-new")).await.unwrap_err().message;
        assert!(refused.contains("chat-bus"), "{refused}");
    }

    /// An add that retires, or merges into, another session's active task.
    #[tokio::test]
    async fn an_add_may_not_replace_or_merge_into_another_sessions_active_task() {
        let (_dir, state) = scratch().await;
        let task = put(&state, Status::Active, Some("aaaaaaaa-1")).await;
        let replace = by(json!({"content": "A newer note", "replace_ids": [task.id]}), "codex", "bbbbbbbb-2");
        let refused = call(&state, "add", replace.clone()).await.unwrap_err().message;
        assert!(refused.contains("aaaaaaaa"), "{refused}");
        assert!(state.episodic.get(&task.id).await.unwrap().is_some(), "the task stays");
        // The same words again would merge into it.
        let same = by(json!({"content": task.content, "type": "decision", "tier": "episodic"}), "codex", "bbbbbbbb-2");
        let merged = call(&state, "add", same).await.unwrap_err().message;
        assert!(merged.contains("aaaaaaaa"), "{merged}");
        // The holder may replace it; a new row carries the writer.
        let ok = by(json!({"content": "A newer note", "replace_ids": [task.id]}), "claude-code", "aaaaaaaa-1");
        let added = call(&state, "add", ok).await.unwrap();
        assert_eq!(added["fact"]["writer_session"], "aaaaaaaa-1");
        assert!(state.episodic.get(&task.id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_delete_of_another_sessions_active_task_is_refused() {
        let (_dir, state) = scratch().await;
        let task = put(&state, Status::Active, Some("aaaaaaaa-1")).await;
        assert!(call(&state, "delete", by(json!({"id": task.id}), "codex", "bbbbbbbb-2")).await.is_err());
        assert!(state.episodic.get(&task.id).await.unwrap().is_some());
        let gone = call(&state, "delete", json!({"id": task.id})).await.unwrap();
        assert_eq!(gone["removed"], true, "the person's page may");
    }

    /// A commit naming the task is the same write: another session's active
    /// task is left, said per task, and the tasks around it still move.
    #[tokio::test]
    async fn a_commit_may_not_move_another_sessions_active_task() {
        let (_dir, state) = scratch().await;
        let held = put(&state, Status::Active, Some("aaaaaaaa-1")).await;
        let free = put(&state, Status::Todo, None).await;
        let message = format!("hives\n\nTask: {}\nTask: {} close", held.id, free.id);
        let sha = "0123456789abcdef0123456789abcdef01234567";
        let said = call(&state, "task_commit", by(json!({"message": message, "sha": sha}), "codex", "bbbbbbbb-2")).await.unwrap();
        assert_eq!(said["tasks"][0]["action"], "held", "{said}");
        assert!(said["tasks"][0]["note"].as_str().unwrap().contains("aaaaaaaa"), "{said}");
        assert_eq!(said["tasks"][1]["action"], "closed", "{said}");
        assert_eq!(now(&state, &held.id).await.content, held.content, "no line was written");
        // The holder's own commit moves it, and a bare hook (no session) too.
        let again = call(&state, "task_commit", by(json!({"message": message, "sha": sha}), "claude-code", "aaaaaaaa-1")).await.unwrap();
        assert_eq!(again["tasks"][0]["action"], "advanced", "{again}");
    }

    /// `task_get` says who wrote each task last and how long ago.
    #[tokio::test]
    async fn task_get_shows_the_last_writer_and_age() {
        let (_dir, state) = scratch().await;
        let task = put(&state, Status::Active, Some("aaaaaaaa-1")).await;
        let listed = call(&state, "tasks", json!({})).await.unwrap();
        let item = &listed["tasks"][0];
        assert_eq!(item["id"], task.id.as_str());
        assert_eq!(item["writer"]["host"], "claude-code");
        assert_eq!(item["writer"]["session"], "aaaaaaaa-1");
        assert_eq!(item["writer"]["age"], "7 min ago");
        let at = item["writer"]["at"].as_str().expect("the write's time, for the board");
        assert!(DateTime::parse_from_rfc3339(at).is_ok(), "{at}");
        // One written by no session shows none.
        let page = put(&state, Status::Todo, None).await;
        let one = call(&state, "tasks", json!({"task_id": page.id})).await.unwrap();
        assert!(one["task"].get("writer_session").is_none());
    }

    /// A row written before the field: its last writer is the session that
    /// created it, on its host.
    #[tokio::test]
    async fn an_old_row_reads_its_creating_session_as_its_last_writer() {
        let (_dir, state) = scratch().await;
        let mut old = Row::new("Old task\n[2026-12-01] opened", MemoryType::Decision, Origin::Agent);
        old.tier = Tier::Episodic;
        old.status = Status::Active;
        old.source_session = Some("oooooooo-0".into());
        old.host = Some("codex".into());
        state.episodic.insert(std::slice::from_ref(&old)).await.unwrap();
        let listed = call(&state, "tasks", json!({})).await.unwrap();
        assert_eq!(listed["tasks"][0]["writer"]["session"], "oooooooo-0");
        let refused = call(&state, "update", by(json!({"id": old.id, "status": "close"}), "claude-code", "bbbbbbbb-2"))
            .await
            .unwrap_err()
            .message;
        assert!(refused.contains("codex session oooooooo"), "{refused}");
        call(&state, "update", by(json!({"id": old.id, "log_line": "mine"}), "codex", "oooooooo-0")).await.unwrap();
    }
}
