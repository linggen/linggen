//! `update`: patch one row by id — set/clear twins, `~` expansion, core
//! forcing no scope and no index, and the move across tables when the tier
//! patch crosses the semantic/episodic line.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::index::Asked;
use crate::memory::Memory as Row;
use crate::memory::{MemoryPatch, MemoryStore, Tier};
use crate::ops::memory::claim;
use crate::ops::memory::dto::{fact_public, UpdateRequest};
use crate::ops::memory::place::{
    check_cap, lock_tier, scope_patch, tier_rank, Warrant,
};
use crate::ops::memory::stores_for_read;
use crate::ops::memory::voice::{self, guard_user_voice, VoiceAction};
use chrono::{SubsecRound, Utc};
use serde_json::Value;
use std::sync::Arc;

pub(in crate::ops) async fn update(state: &Memory, req: UpdateRequest) -> Result<Value, MemError> {
    if req.log_line.is_some() && req.from.is_some() {
        return Err(MemError::bad_request(
            "log_line adds one line to the row; send it without from",
        ));
    }
    let new_text = req.content.is_some();
    let warrant = Warrant::of(req.user_directed, req.dream);
    let writer = claim::Writer::of(&req.by, req.dream);
    // To call the person's words someone else's is the first step of
    // rewriting them.
    let rewrites = req.content.is_some() || req.from.is_some_and(|from| from != crate::memory::Origin::User);
    // `~/…` expands; a relative path is no directory and is refused.
    let scope_dir = match req.scope_dir.filter(|d| !d.trim().is_empty()) {
        Some(d) => Some(
            crate::memory::scope::expand(&d, &crate::memory::scope::home())
                .ok_or_else(|| {
                    MemError::bad_request(format!(
                        "scope {d:?} is not an absolute directory (or ~/…)"
                    ))
                })?
                .to_string_lossy()
                .to_string(),
        ),
        None => None,
    };
    let scope_patch = scope_patch(scope_dir, req.clear_scope, req.global);
    let host_patch = match (req.host, req.clear_host) {
        (Some(v), _) => Some(Some(v)),
        (None, true) => Some(None),
        (None, false) => None,
    };
    let occurred_patch = match (req.occurred_at, req.clear_occurred_at) {
        (Some(v), _) => Some(Some(v)),
        (None, true) => Some(None),
        (None, false) => None,
    };

    let asked = Asked::of(req.summary.as_deref(), req.clear_summary, req.dream);
    let mut patch = MemoryPatch {
        content: req.content,
        r#type: req.r#type,
        tier: req.tier,
        status: req.status,
        origin: req.from,
        scope: scope_patch,
        host: host_patch,
        occurred_at: occurred_patch,
        ..Default::default()
    };

    // Locate which table currently holds the row, so a tier patch that
    // crosses the semantic/episodic boundary can be honored by moving the
    // row across tables instead of leaving a tier=episodic row stranded
    // in the semantic table (or vice-versa).
    let mut located: Option<(Arc<MemoryStore>, Row)> = None;
    for store in stores_for_read(state, req.episodic) {
        if let Some(fact) = store.get(&req.id).await? {
            located = Some((store, fact));
            break;
        }
    }
    let Some((current_store, existing)) = located else {
        return Err(MemError::not_found(format!("no fact with id {}", req.id)));
    };
    let whose = req.scope.scope();
    if !whose.admits(&existing) {
        return Err(MemError::not_found(format!("no fact with id {}", req.id)));
    }
    // A write with nothing to change is no edit: the counts an older plugin
    // sends after a turn, or a retired field alone.
    // The summary is part of that: asked at the tier the row has (a tier
    // change is a change, and asks again below).
    let unchanged = asked.clone().settle(existing.summary.as_deref(), existing.tier);
    if patch == MemoryPatch::default() && unchanged.summary == existing.summary && req.log_line.is_none() {
        let mut result = fact_public(&existing);
        if let Some(note) = unchanged.note {
            result[crate::memory::index::NOTE_KEY] = serde_json::json!(note);
        }
        return Ok(result);
    }
    // Another session's active task is not this one's to change.
    claim::check_now(state, std::slice::from_ref(&existing), &writer)?;
    claim::stamp(&mut patch, &writer);
    // What a content write adds to the row's own words, taken before the
    // store settles it: one dated line after them (`[YYYY-MM-DD HH:MM] …`), or
    // nothing (the same words sent back with a status). Such a write has the
    // line's cap, not the old row's length (the 2026-12-14 dream's question
    // on a row written before the cap).
    let only_a_line = patch.content.as_deref().and_then(|sent| match sent == existing.content {
        true => Some(None),
        false => super::settle::appended_line(&existing.content, sent).map(Some),
    });
    if let Some(text) = &req.log_line {
        super::settle::line_text(text)?;
        voice::check(std::slice::from_ref(&existing), VoiceAction::AddLine, warrant)?;
        patch.content.get_or_insert_with(|| existing.content.clone());
    }
    let resumed_status = super::settle::resume_lapsed(&existing, patch.status, &writer);
    let resumed = patch.status.is_none() && resumed_status.is_some();
    patch.status = resumed_status;
    if super::settle::reopening(&existing, patch.status) {
        voice::check(std::slice::from_ref(&existing), VoiceAction::Reopen, warrant)?;
    }
    let mut log_check = None;
    if let Some(content) = patch.content.as_mut() {
        let mut sent = std::mem::take(content);
        *content = super::settle::preserve(&existing, &sent);
        // After the old lines are back: the new one is the last.
        if let Some(text) = &req.log_line {
            *content = super::settle::add_line(content, text)?;
            sent = super::settle::add_line(&sent, text)?;
        }
        if super::settle::unsettled(&existing) {
            log_check = Some(super::settle::check_log(&existing.content, &sent, content)?);
        }
    }
    patch.status = super::settle::changed_status(&existing, patch.status, patch.content.as_deref());
    super::settle::why_todo(Some(&existing), patch.status, patch.content.as_deref().unwrap_or(&existing.content))?;
    super::settle::require_waiting_for(patch.status.unwrap_or(existing.status), patch.content.as_deref().unwrap_or(&existing.content))?;
    crate::ops::tasks::check_dates(
        state,
        &whose,
        patch.status.unwrap_or(existing.status),
        Some(&existing.content),
        patch.content.as_deref().unwrap_or(&existing.content),
    )
    .await?;
    super::settle::raise(&existing, patch.status.unwrap_or(existing.status), patch.tier.unwrap_or(existing.tier), warrant)?;
    // A content rewrite of an existing row is the same violation class
    // as an add-with-replace_ids; metadata-only patches stay unguarded.
    // Checked after the account, so the guard never quotes another
    // person's row.
    if rewrites {
        guard_user_voice(
            state,
            std::slice::from_ref(&req.id),
            VoiceAction::Rewrite,
            warrant,
        )
        .await?;
    }
    // New words get a new vector in this same update (a call that brings
    // words before the model is warm was kept, `call::kept`); the same
    // words again (or no content) embed nothing.
    if let Some(content) = patch.content.as_ref().filter(|c| **c != existing.content) {
        let vector = state
            .embedder()
            .await?
            .embed_passage(content.clone())
            .await
            .map_err(MemError::internal)?;
        patch.vector = Some(Some(vector));
        patch.links = Some(super::links::derive(state, &whose, content, &req.id).await?);
    }

    let mut target_tier = patch.tier.unwrap_or(existing.tier);
    let mut placement = None;
    let from = patch.origin.unwrap_or(existing.origin);
    let content = patch.content.as_deref().unwrap_or(&existing.content);
    if tier_rank(target_tier) > tier_rank(existing.tier) {
        // A raise follows the same placement decision as an add (`lock_tier`).
        // An unwarranted raise is refused; the dream's non-fact lands semantic.
        let ty = patch.r#type.unwrap_or(existing.r#type);
        let (allowed, placed) = lock_tier(target_tier, existing.tier, ty, from, content, warrant)?;
        if let Some(line) = placed {
            if warrant != Warrant::Dream || allowed != Tier::Semantic {
                return Err(MemError::bad_request(format!("not moved up — {line}")));
            }
            target_tier = allowed;
            patch.tier = Some(allowed);
            placement = Some(line);
        }
    } else if new_text || target_tier != existing.tier {
        // Metadata-only patches leave an old long row alone, and so does an
        // added line, which has a cap of its own (`log_line`, or one sent
        // after the row's words, `only_a_line`).
        match only_a_line.filter(|_| target_tier == existing.tier) {
            Some(line) => {
                line.as_deref().map(super::settle::line_text).transpose()?;
            }
            None => check_cap(target_tier, from, &super::settle::said(&existing, content))?,
        }
    }
    // Core is who the person is: no scope, no index — ever.
    if target_tier == Tier::Core {
        patch.scope = Some(None);
    }
    let settled = asked.settle(existing.summary.as_deref(), target_tier);
    patch.summary = Some(settled.summary);
    let index_note = settled.note;
    if tier_rank(target_tier) < tier_rank(existing.tier) {
        // Down from long-term: for the user's own words the sweep would
        // delete them, so only the person may do it (`voice`).
        voice::check(
            std::slice::from_ref(&existing),
            VoiceAction::MoveDown,
            warrant,
        )?;
    }
    let target_is_episodic = matches!(target_tier, Tier::Episodic);
    let current_is_episodic = Arc::ptr_eq(&current_store, &state.episodic);

    if current_is_episodic == target_is_episodic {
        // Same-table update — delete+reinsert inside one store.
        let updated = current_store
            .update(&req.id, &patch)
            .await?
            .ok_or_else(|| MemError::not_found(format!("no fact with id {}", req.id)))?;
        if target_is_episodic {
            judged_after(state, &existing, &updated, warrant).await?;
        }
        let mut result = fact_public(&updated);
        if let Some(line) = placement {
            result["placed"] = serde_json::json!(line);
        }
        if resumed {
            result["resumed"] = serde_json::json!(true);
        }
        if let Some(check) = &log_check {
            result["log"] = check.to_json();
        }
        if let Some(note) = index_note {
            result[crate::memory::index::NOTE_KEY] = serde_json::json!(note);
        }
        return Ok(result);
    }

    // Cross-table move: apply patch in memory, insert into the target, then
    // delete from the source — a failure between leaves two copies, never
    // none. Preserves the id, and the vector unless the content changed.
    let target_store = if target_is_episodic {
        Arc::clone(&state.episodic)
    } else {
        Arc::clone(&state.store)
    };
    let mut moved = existing;
    patch.apply(&mut moved);
    moved.tier = target_tier;
    moved.updated_at = Some(Utc::now().trunc_subsecs(6));
    target_store.insert(std::slice::from_ref(&moved)).await?;
    current_store.delete(&req.id).await?;
    if target_is_episodic {
        // Down from long-term: it was judged before; see `mark_kept`.
        crate::ops::days::mark_kept(&state.data_dir, &[&moved]).await?;
    }
    let mut result = fact_public(&moved);
    if let Some(line) = placement {
        result["placed"] = serde_json::json!(line);
    }
    if resumed {
        result["resumed"] = serde_json::json!(true);
    }
    if let Some(check) = &log_check {
        result["log"] = check.to_json();
    }
    if let Some(note) = index_note {
        result[crate::memory::index::NOTE_KEY] = serde_json::json!(note);
    }
    Ok(result)
}

/// After a write onto a short-term row: the dream's own leaves it judged,
/// anyone else's change of its words or its status has it judged once more.
pub(super) async fn judged_after(state: &Memory, was: &Row, now: &Row, warrant: Warrant) -> Result<(), MemError> {
    if was.updated_at == now.updated_at {
        return Ok(());
    }
    if warrant == Warrant::Dream {
        return crate::ops::days::mark_kept(&state.data_dir, &[now]).await;
    }
    if was.content != now.content || was.status != now.status {
        return crate::ops::days::unmark_kept(&state.data_dir, &now.id).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::{MemoryType, Origin};
    use std::path::Path;

    #[cfg(unix)]
    fn set_mode(dir: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        for entry in walkdir(dir) {
            std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    /// Every directory under `dir`, `dir` itself last.
    #[cfg(unix)]
    fn walkdir(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            if entry.file_type().unwrap().is_dir() {
                out.extend(walkdir(&entry.path()));
            }
        }
        out.push(dir.to_path_buf());
        out
    }

    /// A move between tables writes the target before it deletes the
    /// source: when the target cannot be written, the row stays where it was.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_move_whose_target_write_fails_keeps_the_source_row() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = crate::handle::scratch_state(
            dir.path(),
            std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
        )
        .await;
        let mut staged = Row::new("Alex keeps bees", MemoryType::Fact, Origin::Agent);
        staged.tier = Tier::Episodic;
        state.episodic.insert(&[staged.clone()]).await.unwrap();

        let target = crate::memory::maintenance::db_dir(dir.path()).join("semantic.lance");
        set_mode(&target, 0o555);
        let req: UpdateRequest = serde_json::from_value(
            serde_json::json!({"id": staged.id, "tier": "semantic", "dream": true}),
        )
        .unwrap();
        let moved = update(&state, req).await;
        set_mode(&target, 0o755);

        assert!(moved.is_err(), "the target write was refused: {moved:?}");
        assert!(state.episodic.get(&staged.id).await.unwrap().is_some());
    }

    async fn call(
        state: &Arc<Memory>,
        verb: &str,
        args: serde_json::Value,
    ) -> Result<Value, MemError> {
        state
            .call(&crate::Who::Owner, verb, args)
            .await?
            .into_result()
    }

    async fn patch(state: &Memory, args: serde_json::Value) -> Result<Value, MemError> {
        update(state, serde_json::from_value(args).unwrap()).await
    }

    #[tokio::test]
    async fn lapsed_task_returns_only_to_its_last_writer() {
        use crate::memory::Status;
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        for (case, host, session, lapse, status, expected) in [
            ("own", "host", "one", true, None, "active"),
            ("other", "host", "two", true, None, "todo"),
            ("other host", "other", "one", true, None, "todo"),
            ("fallback", "host", "one", true, None, "active"),
            ("own todo", "host", "one", false, None, "todo"),
            ("explicit", "host", "one", true, Some("close"), "close"),
        ] {
            let mut row = Row::new(format!("Task {case}"), MemoryType::Fact, Origin::Agent);
            row.tier = Tier::Episodic;
            row.status = Status::Todo;
            if case == "fallback" {
                row.host = Some("host".into());
                row.source_session = Some("one".into());
            } else {
                row.writer_host = Some("host".into());
                row.writer_session = Some("one".into());
            }
            if lapse {
                row.content = super::super::settle::untouched(&row, "2026-12-17 10:00").content.unwrap();
            } else {
                row.content.push_str("\n[2026-12-17 10:00] my reason");
            }
            state.episodic.insert(std::slice::from_ref(&row)).await.unwrap();
            let mut args = serde_json::json!({"id": row.id, "log_line": "next step", "writer_host": host, "writer_session": session});
            if let Some(status) = status { args["status"] = serde_json::json!(status); }
            let answer = patch(&state, args).await.unwrap();
            assert_eq!(answer["status"], expected, "{case}: {answer}");
            assert_eq!(answer.get("resumed").and_then(Value::as_bool), (case == "own" || case == "fallback").then_some(true), "{case}: {answer}");
        }
    }

    #[tokio::test]
    async fn waiting_requires_what_the_person_must_do() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        for content in ["Task\n[2026-12-01] asked", "Task\n等你:   \n[2026-12-01] asked"] {
            assert!(call(&state, "add", serde_json::json!({"content":content,"status":"waiting"})).await.is_err());
        }
        call(&state, "add", serde_json::json!({"content":"Another task\n等你: Try it\n[2026-12-01] asked","status":"waiting"})).await.unwrap();
        let task = call(&state, "add", serde_json::json!({"content":"Task\n[2026-12-01] opened","status":"todo"})).await.unwrap();
        let id = task["fact"]["id"].as_str().unwrap();
        assert!(call(&state, "update", serde_json::json!({"id":id,"status":"waiting","log_line":"asked"})).await.is_err());
        call(&state, "update", serde_json::json!({"id":id,"status":"waiting","content":"Task\n等你: Choose a date\n[2026-12-01] opened\n[2026-12-02] asked"})).await.unwrap();
        assert!(call(&state, "update", serde_json::json!({"id":id,"content":"Task\n等你: \n[2026-12-01] opened\n[2026-12-02] asked"})).await.is_err());
    }

    #[tokio::test]
    async fn waiting_requires_a_new_line_and_a_short_term_row() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let task = call(&state, "add", serde_json::json!({"content":"Ask the person\n[2026-12-01] opened", "status":"todo"})).await.unwrap();
        let id = task["fact"]["id"].as_str().unwrap();
        assert!(call(&state, "update", serde_json::json!({"id":id,"status":"waiting"})).await.is_err());
        call(&state, "update", serde_json::json!({"id":id,"status":"waiting","content":"Ask the person\n等你: Choose\n[2026-12-01] opened\n[2026-12-02] asked for a decision"})).await.unwrap();
        assert!(call(&state, "update", serde_json::json!({"id":id,"tier":"semantic","user_directed":true})).await.is_err());
        assert!(call(&state, "add", serde_json::json!({"content":"A rule\n[2026-12-01] asked", "status":"waiting", "tier":"semantic", "user_directed":true})).await.is_err());
    }

    #[tokio::test]
    async fn an_unsettled_row_cannot_be_raised_by_the_dream() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let added = call(&state, "add", serde_json::json!({"content": "未完成\n[2026-12-01] 待定", "status": "todo"}))
            .await
            .unwrap();
        let id = added["fact"]["id"].as_str().unwrap();
        let result = call(&state, "update", serde_json::json!({"id": id, "tier": "semantic", "dream": true})).await;
        assert!(result.is_err(), "an unsettled row must stay short-term: {result:?}");
    }

    #[tokio::test]
    async fn settlement_updates_keep_logs_and_protect_user_voice() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let added = call(&state, "add", serde_json::json!({"content":"原文", "from":"user"})).await.unwrap();
        let id = added["fact"]["id"].as_str().unwrap();
        assert!(call(&state, "update", serde_json::json!({"id":id,"status":"todo","content":"篡改\n[2026-11-30] 开始"})).await.is_err());
        assert!(call(&state, "add", serde_json::json!({"content":"原文","status":"active"})).await.is_err());
        // Opened without a reason: refused; with one, by the person.
        assert!(call(&state, "update", serde_json::json!({"id":id,"status":"todo","user_directed":true})).await.is_err());
        call(&state, "update", serde_json::json!({"id":id,"status":"todo","content":"原文\n[2026-11-30] 开始","user_directed":true})).await.unwrap();
        call(&state, "update", serde_json::json!({"id":id,"content":"现状\n[2026-12-01] 第一次\n[2026-12-02] 第二次"})).await.unwrap();
        assert!(call(&state, "update", serde_json::json!({"id":id,"content":"梦改", "dream":true})).await.is_err());
        let result = call(&state, "update", serde_json::json!({"id":id,"content":"新现状\n[2026-12-03] 第三次", "status":"close"})).await.unwrap();
        assert_eq!(result["content"], "新现状\n[2026-11-30] 开始\n[2026-12-01] 第一次\n[2026-12-02] 第二次\n[2026-12-03] 第三次");
        // A closed task edited stays closed: it does not drop off the board.
        let result = call(&state, "update", serde_json::json!({"id":id,"content":"修订", "user_directed":true})).await.unwrap();
        assert_eq!(result["status"], "close");
    }

    /// The dream's door (`log_line`): the store adds one dated line to a
    /// long-term row in the person's words and changes no other character
    /// of it; the new text has its own vector. Nobody else may, and it
    /// carries nothing but one line.
    #[tokio::test]
    async fn the_dream_adds_one_line_to_the_persons_row_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        // Over the cap, with a blank line and trailing space: kept as it is.
        let words = format!("Alex ships \"3.0\" in May \n\n{}  ", "bees ".repeat(130));
        let mut rows = Vec::new();
        for (tier, indexed) in [(Tier::Semantic, false), (Tier::Semantic, true), (Tier::Core, false)] {
            let mut row = Row::new(&words, MemoryType::Fact, Origin::User);
            row.tier = tier;
            row.summary = indexed.then(|| "bees".to_string());
            state.store.insert(std::slice::from_ref(&row)).await.unwrap();
            rows.push(row);
        }
        let said = "the tag list says 3.0 is out; closed?";
        let ask = serde_json::json!({"status": "todo", "log_line": " the tag list says 3.0 is out; closed? "});
        let with = |id: &str, more: serde_json::Value| {
            let mut args = ask.clone();
            args["id"] = serde_json::json!(id);
            args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            args
        };
        for row in &rows {
            // An everyday caller, and the dream with a rewrite in its hands.
            for more in [
                serde_json::json!({}),
                serde_json::json!({"dream": true, "content": "Alex ships 4.0"}),
                serde_json::json!({"dream": true, "from": "derived"}),
                serde_json::json!({"dream": true, "log_line": "one\ntwo"}),
                serde_json::json!({"dream": true, "log_line": "one\rtwo"}),
                serde_json::json!({"dream": true, "log_line": "one\u{2028}two"}),
                serde_json::json!({"dream": true, "log_line": "  "}),
                serde_json::json!({"dream": true, "log_line": "x".repeat(301)}),
            ] {
                let args = with(&row.id, more);
                assert!(call(&state, "update", args.clone()).await.is_err(), "{args}");
            }
            assert_eq!(state.store.get(&row.id).await.unwrap().unwrap().content, words);
            // Twice: a call sent again says it once.
            for _ in 0..2 {
                call(&state, "update", with(&row.id, serde_json::json!({"dream": true}))).await.unwrap();
            }
            let now = state.store.get(&row.id).await.unwrap().unwrap();
            // One line, stamped with the minute (read back, not guessed: the
            // minute may turn between the write and this check).
            let (kept, added) = now.content.rsplit_once('\n').unwrap();
            assert_eq!(kept, words);
            assert!(crate::ops::memory::settle::log_line(added) && added.len() == 18 + 1 + said.len(), "{added}");
            assert!(added.ends_with(&format!("] {said}")), "{added}");
            assert!(crate::ops::memory::settle::unsettled(&now));
            assert_eq!((now.origin, now.tier, &now.summary), (row.origin, row.tier, &row.summary));
            let want = state.embedder().await.unwrap().embed_passage(now.content.clone()).await.unwrap();
            assert_eq!(now.vector, Some(want));
        }
        // The person's own word opens the same door.
        call(&state, "update", with(&rows[0].id, serde_json::json!({"user_directed": true, "log_line": "yes, out"}))).await.unwrap();
        // A short-term row of theirs is not the dream's to write on.
        let added = call(&state, "add", serde_json::json!({"content":"原文", "from":"user"})).await.unwrap();
        let id = added["fact"]["id"].as_str().unwrap();
        assert!(call(&state, "update", serde_json::json!({"id": id, "log_line": "x", "dream": true})).await.is_err());
    }

    /// The length cap is for what a write says itself: an added line passes
    /// it, and the log lines an open row holds do not count against the
    /// correction that settles it.
    #[tokio::test]
    async fn a_doubted_rows_lines_do_not_count_against_its_correction() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let mut row = Row::new("b".repeat(590), MemoryType::Fact, Origin::Agent);
        row.tier = Tier::Semantic;
        state.store.insert(std::slice::from_ref(&row)).await.unwrap();
        let doubt = serde_json::json!({"id": row.id, "status": "todo", "log_line": "l".repeat(200), "dream": true});
        let doubted = call(&state, "update", doubt).await.unwrap()["content"].as_str().unwrap().to_string();
        let log = doubted.lines().last().unwrap();
        let long = format!("{}\n{log}", "c".repeat(601));
        assert!(call(&state, "update", serde_json::json!({"id": row.id, "content": long})).await.is_err());
        for text in ["c".repeat(590), format!("{}\n{log}", "d".repeat(590))] {
            let fixed = call(&state, "update", serde_json::json!({"id": row.id, "content": text})).await.unwrap();
            assert!(fixed["content"].as_str().unwrap().ends_with(log));
        }
        call(&state, "update", serde_json::json!({"id": row.id, "status": "close"})).await.unwrap();
    }

    /// Whose words a row holds is changed by the person alone.
    #[tokio::test]
    async fn a_row_is_not_taken_out_of_the_persons_voice_first() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let added = call(&state, "add", serde_json::json!({"content":"原文", "from":"user"})).await.unwrap();
        let id = added["fact"]["id"].as_str().unwrap();
        for more in [serde_json::json!({}), serde_json::json!({"dream": true})] {
            let mut args = serde_json::json!({"id": id, "from": "derived"});
            args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            assert!(call(&state, "update", args).await.is_err());
        }
        call(&state, "update", serde_json::json!({"id": id, "from": "derived", "user_directed": true})).await.unwrap();
    }

    #[tokio::test]
    async fn unsettled_log_lines_survive_all_some_and_no_drops() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        for (n, input) in ["现在", "现在\n[2026-12-02] 第二次", "现在\n[2026-12-01] 第一次\n[2026-12-02] 第二次"].iter().enumerate() {
            let old = format!("初始 {n}\n[2026-12-01] 第一次\n[2026-12-02] 第二次");
            let added = call(&state, "add", serde_json::json!({"content":old,"status":"todo"})).await.unwrap();
            let id = added["fact"]["id"].as_str().unwrap();
            let result = call(&state, "update", serde_json::json!({"id":id,"content":input})).await.unwrap();
            assert_eq!(result["content"], "现在\n[2026-12-01] 第一次\n[2026-12-02] 第二次");
            // The answer says what the store put back, the same turn.
            assert_eq!(result["log"]["restored"].as_array().unwrap().len(), 2 - n, "{result}");
            assert_eq!(result["log"]["top_changed"], true);
        }
    }

    /// A content change re-embeds the row in the same update — in its own
    /// table and when it moves — so search ranks it by what it says now.
    #[tokio::test]
    async fn a_content_change_re_embeds_the_row() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let embedder = state.embedder().await.unwrap();
        for (tier, to) in [("semantic", "semantic"), ("episodic", "semantic")] {
            let added = call(
                &state,
                "add",
                serde_json::json!({"content": "Alex keeps bees", "tier": tier, "dream": true}),
            )
            .await
            .unwrap();
            let id = added["fact"]["id"].as_str().unwrap().to_string();
            let new = format!("Alex races sailboats ({tier} to {to})");
            call(
                &state,
                "update",
                serde_json::json!({"id": id, "content": new, "tier": to, "dream": true}),
            )
            .await
            .unwrap();
            let row = state.store.get(&id).await.unwrap().unwrap();
            let want = Arc::clone(&embedder)
                .embed_passage(new.clone())
                .await
                .unwrap();
            assert!(
                row.vector == Some(want),
                "{tier} → {to}: the old vector was kept"
            );
        }
    }

    /// Only a content change embeds: with the model still warming, the
    /// verb answers a metadata patch (or the same words again) without the
    /// model, and a new content needs it. (The verb itself, below the
    /// call's keeping of writes that bring words, `call::kept`.)
    #[tokio::test]
    async fn an_update_that_changes_no_content_does_not_embed() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let mut row = Row::new("Alex keeps bees", MemoryType::Fact, Origin::Agent);
        row.tier = Tier::Semantic;
        state.store.insert(&[row.clone()]).await.unwrap();
        let (release, warmup) =
            crate::hosted::hold_embedding_warmup(&state, std::time::Duration::from_millis(50))
                .await;

        let meta = serde_json::json!({"id": row.id, "summary": "bees", "content": "Alex keeps bees", "dream": true});
        assert!(patch(&state, meta).await.is_ok());
        let rewrite = serde_json::json!({"id": row.id, "content": "Alex races sailboats"});
        assert!(patch(&state, rewrite).await.is_err());
        assert_eq!(
            state.store.get(&row.id).await.unwrap().unwrap().content,
            "Alex keeps bees"
        );

        release.send(()).unwrap();
        warmup.await.unwrap();
    }

    /// The 2026-12-14 dream: an old long-term row longer than the cap
    /// (written before it) gets its question as a dated line after its own
    /// words, sent as content. That write has the line's cap; the same words
    /// sent back pass; new words over the cap are still refused.
    #[tokio::test]
    async fn an_old_long_row_takes_a_line_sent_as_content() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let old = "y".repeat(679);
        let mut row = Row::new(&old, MemoryType::Fact, Origin::Agent);
        row.tier = Tier::Semantic;
        state.store.insert(&[row.clone()]).await.unwrap();

        let sent = format!("{old}\n[2026-12-14] still so? evidence could not be read");
        let asked = serde_json::json!({"id": row.id, "status": "todo", "content": sent, "dream": true});
        let r = patch(&state, asked).await;
        assert!(r.is_ok(), "{r:?}");
        let now = state.store.get(&row.id).await.unwrap().unwrap();
        assert_eq!(now.content, sent);

        let same = serde_json::json!({"id": row.id, "content": sent, "summary": "y", "dream": true});
        let r = patch(&state, same).await;
        assert!(r.is_ok(), "{r:?}");
        let long_line = format!("{sent}\n[2026-12-14] {}", "l".repeat(301));
        let e = patch(&state, serde_json::json!({"id": row.id, "content": long_line, "dream": true})).await.unwrap_err();
        assert!(e.message.contains("the limit is 300"), "{e:?}");
        let reworded = format!("{}\n[2026-12-14] ok", "z".repeat(679));
        let e = patch(&state, serde_json::json!({"id": row.id, "content": reworded, "dream": true})).await.unwrap_err();
        assert!(e.message.contains("too long for semantic"), "{e:?}");
    }

    #[tokio::test]
    async fn dream_core_preference_update_lands_in_semantic_and_existing_core_stays() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        for tier in [Tier::Episodic, Tier::Semantic, Tier::Core] {
            let mut row = Row::new("prefers tea", MemoryType::Preference, Origin::Agent);
            row.tier = tier;
            if tier == Tier::Episodic {
                state.episodic.insert(&[row.clone()]).await.unwrap();
            } else {
                state.store.insert(&[row.clone()]).await.unwrap();
            }
            let result = patch(
                &state,
                serde_json::json!({"id": row.id, "tier": "core", "dream": true}),
            )
            .await
            .unwrap();
            assert_eq!(
                result["tier"],
                if tier == Tier::Core {
                    "core"
                } else {
                    "semantic"
                }
            );
            if tier != Tier::Core {
                assert_eq!(
                    result["placed"],
                    "semantic: core holds only facts of who the person is"
                );
            }
            assert_eq!(
                state.store.get(&row.id).await.unwrap().unwrap().tier,
                if tier == Tier::Core {
                    Tier::Core
                } else {
                    Tier::Semantic
                }
            );
        }
    }

    /// An update that names nothing to change: the call works and the row is
    /// as it was, its age too.
    #[tokio::test]
    async fn an_update_that_changes_nothing_is_no_edit() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let mut row = Row::new("Alex keeps bees", MemoryType::Fact, Origin::User);
        row.tier = Tier::Episodic;
        state.episodic.insert(std::slice::from_ref(&row)).await.unwrap();
        for more in [
            serde_json::json!({}),
            serde_json::json!({"user_directed": true}),
        ] {
            let mut args = serde_json::json!({"id": row.id});
            args.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            assert_eq!(call(&state, "update", args).await.unwrap()["id"], row.id);
            assert_eq!(state.episodic.get(&row.id).await.unwrap().unwrap(), row);
        }
        assert!(call(&state, "update", serde_json::json!({"id": "nope"})).await.is_err());
    }

    /// In and out of the index: the agent's own line and clear, on a row that
    /// is long-term.
    #[tokio::test]
    async fn a_row_enters_the_index_by_its_summary_and_leaves_when_it_is_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let added = call(&state, "add", serde_json::json!({"content": "Run the tests first, always", "tier": "semantic", "user_directed": true})).await.unwrap();
        let id = added["fact"]["id"].as_str().unwrap().to_string();
        for (say, want) in [
            (serde_json::json!({"summary": "tests first"}), Some("tests first")),
            (serde_json::json!({"summary": ""}), None),
            (serde_json::json!({"summary": "tests first"}), Some("tests first")),
            // The agent's line replaces its own.
            (serde_json::json!({"summary": "run tests first"}), Some("run tests first")),
            // Filled in beside a change, an empty one says nothing.
            (serde_json::json!({"type": "preference", "summary": ""}), Some("run tests first")),
            (serde_json::json!({"clear_summary": true}), None),
        ] {
            let mut args = say.clone();
            args["id"] = serde_json::json!(id);
            let row = call(&state, "update", args).await.unwrap();
            assert_eq!(row.get("summary").and_then(Value::as_str), want, "{say}");
            assert!(row.get("indexed").is_none(), "{row}");
            assert!(row.get(crate::memory::index::NOTE_KEY).is_none(), "{row}");
        }
    }

    /// An agent's line on a long-term row is taken on an add and on an
    /// update; on a short-term row it is dropped and the answer says why,
    /// the call not refused (`memory::index`).
    #[tokio::test]
    async fn an_agents_summary_is_kept_on_a_long_term_row_and_dropped_on_a_short_term_one() {
        use crate::memory::index::{NOTE_KEY, NOT_LONG_TERM};
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let rule = call(&state, "add", serde_json::json!({"content": "Run the tests first, always", "summary": "tests first", "tier": "semantic", "user_directed": true})).await.unwrap();
        assert_eq!(rule["fact"]["summary"], "tests first", "{rule}");
        assert!(rule.get(NOTE_KEY).is_none(), "{rule}");
        let note = call(&state, "add", serde_json::json!({"content": "Tried the tests first today", "summary": "tests first today"})).await.unwrap();
        assert_eq!(note["fact"]["tier"], "episodic", "{note}");
        assert!(note["fact"].get("summary").is_none(), "{note}");
        assert_eq!(note[NOTE_KEY], NOT_LONG_TERM);
        let id = note["fact"]["id"].as_str().unwrap().to_string();
        let said = call(&state, "update", serde_json::json!({"id": id, "summary": "tests first today"})).await.unwrap();
        assert!(said.get("summary").is_none(), "{said}");
        assert_eq!(said[NOTE_KEY], NOT_LONG_TERM);
        // Raised with its line in one call, it is a standing rule.
        let raised = call(&state, "update", serde_json::json!({"id": id, "summary": "tests first today", "tier": "semantic", "user_directed": true})).await.unwrap();
        assert_eq!(raised["summary"], "tests first today", "{raised}");
        assert!(raised.get(NOTE_KEY).is_none(), "{raised}");
    }

    /// The dream fills a standing rule's missing line and never rewrites or
    /// clears one (`memory::index`): said as kept, the call not refused.
    #[tokio::test]
    async fn the_dream_fills_a_missing_summary_and_never_overwrites_one() {
        use crate::memory::index::{NOTE_KEY, THE_DREAM_ONLY_FILLS};
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let bare = call(&state, "add", serde_json::json!({"content": "Run the tests first, always", "tier": "semantic", "user_directed": true})).await.unwrap();
        let id = bare["fact"]["id"].as_str().unwrap().to_string();
        let filled = call(&state, "update", serde_json::json!({"id": id, "summary": "tests first", "dream": true})).await.unwrap();
        assert_eq!(filled["summary"], "tests first", "{filled}");
        assert!(filled.get(NOTE_KEY).is_none(), "{filled}");
        for say in [
            serde_json::json!({"summary": "something else"}),
            serde_json::json!({"summary": ""}),
            serde_json::json!({"clear_summary": true}),
            serde_json::json!({"summary": "something else", "user_directed": true, "type": "preference"}),
        ] {
            let mut args = say.clone();
            args["id"] = serde_json::json!(id);
            args["dream"] = serde_json::json!(true);
            let row = call(&state, "update", args).await.unwrap();
            assert_eq!(row["summary"], "tests first", "{say}");
            assert_eq!(row[NOTE_KEY], THE_DREAM_ONLY_FILLS, "{say}");
        }
        // The agent's own line still replaces it.
        let agent = call(&state, "update", serde_json::json!({"id": id, "summary": "tests first, always"})).await.unwrap();
        assert_eq!(agent["summary"], "tests first, always", "{agent}");
    }

    /// A `replace_ids` merge of a row in the index keeps its line (the first
    /// loser's that has one); an agent's own line beats it, the dream's does
    /// not.
    #[tokio::test]
    async fn a_merge_keeps_the_replaced_rows_line() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let mut ids = Vec::new();
        for (text, line) in [("Alex drinks tea", None), ("Alex drinks green tea, always", Some("green tea")), ("Alex drinks it hot", Some("hot"))] {
            let mut row = Row::new(text, MemoryType::Preference, Origin::Agent);
            row.tier = Tier::Semantic;
            row.summary = line.map(str::to_string);
            state.store.insert(std::slice::from_ref(&row)).await.unwrap();
            ids.push(row.id);
        }
        let merged = call(&state, "add", serde_json::json!({"content": "Alex drinks green tea, hot, always", "replace_ids": ids[..2]})).await.unwrap();
        assert_eq!(merged["fact"]["tier"], "semantic", "{merged}");
        assert_eq!(merged["fact"]["summary"], "green tea", "{merged}");
        let dreamed = call(&state, "add", serde_json::json!({"content": "Alex drinks his tea hot", "replace_ids": [ids[2]], "summary": "hot tea", "dream": true})).await.unwrap();
        assert_eq!(dreamed["fact"]["summary"], "hot", "{dreamed}");
        assert_eq!(dreamed[crate::memory::index::NOTE_KEY], crate::memory::index::THE_DREAM_ONLY_FILLS);
        let said = call(&state, "add", serde_json::json!({"content": "Alex drinks his tea hot, always", "replace_ids": [dreamed["fact"]["id"]], "summary": "hot tea"})).await.unwrap();
        assert_eq!(said["fact"]["summary"], "hot tea", "{said}");
    }
}
