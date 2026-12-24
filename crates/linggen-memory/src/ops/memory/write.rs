//! The add path: one row (`add`) or an import (`add_batch`) — the
//! person check on `replace_ids`, the user-voice guard, cross-tier dedup,
//! and retiring the rows a write replaces.

use crate::error::MemError;
use crate::handle::Memory;
use crate::memory::index::{self, Asked};
use crate::memory::Memory as Row;
use crate::memory::{AccountScope, InsertOutcome, MemoryType, Tier};
use crate::ops::memory::claim;
use crate::ops::memory::dto::{fact_public, AddBatchRequest, AddRequest};
use crate::ops::memory::place::{
    floor_of, lock_tier, resolve_scope, resolve_tier, task_scope, tier_rank, written_scope,
    Warrant,
};
use crate::ops::memory::voice::{guard_user_voice, VoiceAction};
use crate::ops::memory::{pick_store, stores_for_read};
use serde_json::{json, Value};
use std::sync::Arc;

pub(in crate::ops) async fn add(state: &Memory, mut req: AddRequest) -> Result<Value, MemError> {
    if req.content.trim().is_empty() {
        return Err(MemError::bad_request("content must not be empty"));
    }
    let account_id = req.account_id.clone().filter(|a| !a.trim().is_empty());
    let whose = req.writers_scope();
    // The rows this one replaces: their tier and scope carry over. A
    // writer may name only their own account's rows; that is settled
    // before the user-voice guard reads any row, and before anything is
    // written.
    let mut losers = locate_rows(state, &req.replace_ids, &whose).await?;
    let notes = crate::ops::notes::taken(state, &mut req, &mut losers, &whose).await?;
    let warrant = Warrant::of(req.user_directed, req.dream);
    let writer = claim::Writer::of(&req.by, req.dream);
    let action = if notes.is_empty() { VoiceAction::Replace } else { VoiceAction::Gather };
    guard_user_voice(state, &req.replace_ids, action, warrant).await?;
    // Another session's active task is not this one's to retire.
    claim::check_now(state, &losers, &writer)?;

    let skip_dedup = req.skip_dedup;
    let replace_ids = req.replace_ids.clone();
    let asked = resolve_tier(req.tier, req.episodic, &losers);
    let ty = req.r#type.unwrap_or(MemoryType::Fact);
    let from = req.from.unwrap_or_default();
    let (tier, placed) = lock_tier(asked, floor_of(&losers), ty, from, &req.content, warrant)?;
    let status = req.status.unwrap_or_else(|| super::settle::inherited(&losers));
    let (scope, not_given) = match super::settle::makes_task(tier, status) {
        true => task_scope(&req, &losers, tier),
        false => (resolve_scope(&req, &losers, tier), None),
    };
    let mut fact = Row::new(req.content, ty, from);
    fact.tier = tier;
    fact.status = status;
    super::settle::why_todo(None, req.status, &fact.content)?;
    super::settle::require_waiting_for(fact.status, &fact.content)?;
    crate::ops::tasks::check_dates(state, &whose, fact.status, None, &fact.content).await?;
    super::settle::raise(&fact, fact.status, tier, warrant)?;
    for row in &losers {
        super::settle::raise(row, fact.status, tier, warrant)?;
    }
    fact.scope = scope;
    let settled = Asked::of(req.summary.as_deref(), false, req.dream).settle(index::inherited(&losers), tier);
    fact.summary = settled.summary;
    fact.occurred_at = req.occurred_at;
    fact.source_session = req.source_session;
    fact.host = req.host;
    fact.account_id = account_id;
    fact.account_name = req.account_name.filter(|a| !a.trim().is_empty());
    claim::stamp_row(&mut fact, &writer);
    fact.links = Some(super::links::derive(state, &whose, &fact.content, &fact.id).await?);

    // Embed the content so the row is immediately searchable. Serialized +
    // off the async workers so concurrent adds can't stack forward passes.
    let vector = state
        .embedder()
        .await?
        .embed_passage(fact.content.clone())
        .await
        .map_err(MemError::internal)?;
    fact.vector = Some(vector);

    // The text may be that of a row already there, which this write then
    // changes: the same rules as an update of that row.
    let mut same_text = Vec::new();
    if !skip_dedup {
        for store in stores_for_read(state, None) {
            if let Some(existing) = store.find_exact_content_public(&fact.content, fact.r#type, &replace_ids, &whose).await? {
                // The row this add merges into is changed by it.
                claim::check_now(state, std::slice::from_ref(&existing), &writer)?;
                if super::settle::reopening(&existing, Some(fact.status)) {
                    super::voice::check(std::slice::from_ref(&existing), VoiceAction::Reopen, warrant)?;
                }
                super::settle::raise(&existing, super::settle::candidate_status(existing.status, fact.status), fact.tier, warrant)?;
                same_text.push(existing);
            }
        }
    }
    let fact_tier = fact.tier;
    let mut data = write_row(state, fact, &replace_ids, skip_dedup, &whose).await?;
    for was in same_text {
        match locate_row(state, &was.id).await? {
            Some(now) if now.tier == Tier::Episodic => super::update::judged_after(state, &was, &now, warrant).await?,
            _ => {}
        }
    }
    if fact_tier != Tier::Episodic && !notes.is_empty() {
        let fact = data["fact"]["id"].as_str().unwrap_or_default().to_string();
        data["notes"] = json!(state.episodic.put_in_fact(&notes, Some(&fact)).await?);
    }
    if let Some(line) = placed {
        data["placed"] = json!(line);
    }
    if let Some(note) = settled.note {
        data[index::NOTE_KEY] = json!(note);
    }
    // A row it merged into keeps the folder it had.
    if let Some(dir) = not_given.filter(|_| data["fact"]["scope"].is_null()) {
        data["folder"] = json!(crate::ops::reminders::no_folder(&dir));
    }
    Ok(data)
}

/// Write an embedded row: as given (`skip_dedup`), or merged into an exact
/// duplicate of the writer's own account (`whose`; the other table first,
/// then its own); then retire `replace_ids`. Returns the add verb's `data`.
async fn write_row(
    state: &Memory,
    fact: Row,
    replace_ids: &[String],
    skip_dedup: bool,
    whose: &AccountScope,
) -> Result<Value, MemError> {
    let episodic = fact.tier == Tier::Episodic;
    let store = pick_store(state, episodic);
    if skip_dedup {
        store.insert(std::slice::from_ref(&fact)).await?;
        let body = json!({
            "action": "added",
            "fact": fact_public(&fact),
        });
        return Ok(apply_replace_ids(state, replace_ids, &fact.id, body).await);
    }

    // Cross-tier dedup. The single-table `insert_with_dedup` below only
    // catches duplicates inside the chosen store; without this step, a
    // semantic copy and an episodic copy of byte-identical (content, type)
    // would coexist. Tier rank: Core > Semantic > Episodic. The higher-
    // tier row wins; on equal rank (e.g. both semantic) the in-table
    // dedup handles it. See linggen `agents/ling-mem.md` tier-discipline.
    // A write meets only its own account's rows, here and in-table.
    let other = if episodic {
        Arc::clone(&state.store)
    } else {
        Arc::clone(&state.episodic)
    };
    let lower_copy = other
        .find_exact_content_public(&fact.content, fact.r#type, replace_ids, whose)
        .await?;
    if let Some(existing) = &lower_copy {
        let new_rank = tier_rank(fact.tier);
        let existing_rank = tier_rank(existing.tier);
        if existing_rank >= new_rank {
            // Existing row is at the same or higher tier — keep it. Fill
            // what it lacks from the new write, then return as if dedup'd.
            let merged = merge_with_existing(existing, &fact);
            other.update_full_public(&existing.id, &merged).await?;
            let body = json!({
                "action": "merged",
                "similarity": 1.0,
                "previous_id": existing.id,
                "fact": fact_public(&merged),
            });
            return Ok(apply_replace_ids(state, replace_ids, &existing.id, body).await);
        }
        // New row is at a higher tier — promote: write it below, and only
        // then delete the lower-tier copy (a failure between leaves two
        // copies, never none).
    }

    // Never into a row this call replaces: that row is about to be retired.
    let outcome = store
        .insert_with_dedup_except(fact, replace_ids, whose)
        .await?;
    if let Some(lower) = lower_copy {
        let _ = other.delete(&lower.id).await?;
    }
    let survivor = match &outcome {
        crate::memory::InsertOutcome::Added(f) => f.id.clone(),
        crate::memory::InsertOutcome::Merged { fact, .. } => fact.id.clone(),
    };
    Ok(apply_replace_ids(state, replace_ids, &survivor, outcome_public(&outcome)).await)
}

/// The rows `replace_ids` names, wherever they live. A write names only
/// rows of its own account (`whose`): another account's row refuses the
/// whole call. The home account's write skips a missing id; any other
/// account's write is refused for it too, with the same answer as for a
/// row that is not theirs.
async fn locate_rows(
    state: &Memory,
    ids: &[String],
    whose: &AccountScope,
) -> Result<Vec<Row>, MemError> {
    let mut found = Vec::new();
    for id in ids {
        match locate_row(state, id).await? {
            Some(row) if whose.admits(&row) => found.push(row),
            None if whose.is_home() => {}
            _ => return Err(MemError::not_found(format!("no fact with id {id}"))),
        }
    }
    Ok(found)
}

/// One row by id, semantic table first.
pub(in crate::ops) async fn locate_row(state: &Memory, id: &str) -> Result<Option<Row>, MemError> {
    for store in stores_for_read(state, None) {
        if let Some(row) = store.get(id).await? {
            return Ok(Some(row));
        }
    }
    Ok(None)
}

/// Bulk insert N rows in one call: build every row, batch-embed all
/// contents (one gate acquisition), then commit each table's rows with a
/// single `MemoryStore::insert` (one LanceDB version per table, not per
/// row). Empty-content rows are skipped rather than failing the batch.
pub(in crate::ops) async fn add_batch(
    state: &Memory,
    req: AddBatchRequest,
) -> Result<Value, MemError> {
    // Partition by target table up front so each table commits exactly once.
    let mut semantic: Vec<Row> = Vec::new();
    let mut episodic: Vec<Row> = Vec::new();
    // Blanks are skipped; one doesn't abort the whole import.
    let mut rows = Vec::new();
    for mut r in req.facts {
        // A batch row neither replaces nor merges: its scope names nothing.
        let _ = r.writers_scope();
        rows.extend(batch_row(r)?);
    }
    for mut fact in rows {
        let whose = super::links::whose_row(fact.account_id.as_deref());
        fact.links = Some(super::links::derive(state, &whose, &fact.content, &fact.id).await?);
        if fact.tier == Tier::Episodic {
            episodic.push(fact);
        } else {
            semantic.push(fact);
        }
    }

    let mut added = Vec::new();
    for (mut rows, is_episodic) in [(semantic, false), (episodic, true)] {
        if rows.is_empty() {
            continue;
        }
        // One serialized batch embed for the whole group (chunked to the
        // embedder's MAX_EMBED_BATCH internally), then one commit.
        let texts: Vec<String> = rows.iter().map(|f| f.content.clone()).collect();
        let vectors = state
            .embedder()
            .await?
            .embed_passages(texts)
            .await
            .map_err(MemError::internal)?;
        for (f, v) in rows.iter_mut().zip(vectors) {
            f.vector = Some(v);
        }
        pick_store(state, is_episodic).insert(&rows).await?;
        added.extend(rows.iter().map(fact_public));
    }

    Ok(json!({
        "action": "added",
        "count": added.len(),
        "facts": added,
    }))
}

/// One batch-imported row, stamped with the person it was written for;
/// `None` for blank content.
fn batch_row(r: AddRequest) -> Result<Option<Row>, MemError> {
    if r.content.trim().is_empty() {
        return Ok(None);
    }
    let ty = r.r#type.unwrap_or(MemoryType::Fact);
    let from = r.from.unwrap_or_default();
    let asked = resolve_tier(r.tier, r.episodic, &[]);
    let warrant = Warrant::of(r.user_directed, r.dream);
    let (tier, _) = lock_tier(asked, Tier::Episodic, ty, from, &r.content, warrant)?;
    let mut fact = Row::new(r.content, ty, from);
    fact.tier = tier;
    fact.status = r.status.unwrap_or_default();
    if super::settle::waiting(fact.status) {
        super::settle::why_todo(None, Some(fact.status), &fact.content)?;
        super::settle::require_waiting_for(fact.status, &fact.content)?;
        super::settle::raise(&fact, fact.status, tier, warrant)?;
    }
    fact.scope = written_scope(r.scope.or(r.cwd), r.global || tier == Tier::Core);
    // A batch row's own line is taken like any write's (long-term rows only).
    fact.summary = Asked::of(r.summary.as_deref(), false, r.dream).settle(None, tier).summary;
    fact.occurred_at = r.occurred_at;
    fact.source_session = r.source_session;
    fact.host = r.host;
    fact.account_id = r.account_id.filter(|a| !a.trim().is_empty());
    fact.account_name = r.account_name.filter(|a| !a.trim().is_empty());
    claim::stamp_row(&mut fact, &claim::Writer::of(&r.by, r.dream));
    Ok(Some(fact))
}

/// The row a write that lost is kept as (`lost`), and whose it is:
/// short-term, with the account it was fitted to on its machine — an edit
/// names that as its scope alone.
pub(super) fn lost_row(mut req: AddRequest) -> Result<Option<(Row, AccountScope)>, MemError> {
    if req.account_id.is_none() && !req.writer.home {
        req.account_id = req.writer.account.clone();
    }
    let whose = req.writers_scope();
    (req.tier, req.episodic) = (None, true);
    Ok(batch_row(req)?.map(|row| (row, whose)))
}

/// Apply the caller's `replace_ids` deletion sweep across both tables and
/// fold the outcome into `body`.
///
/// `replace_ids` are the losers the user picked against via AskUser; they
/// are deleted regardless of which tier they live in (the caller doesn't
/// track tier). Failures are surfaced (`replaced_failed`) but never abort
/// the add — the insert is the load-bearing operation.
///
/// This runs on **every** add return path (added / merged / promoted). It
/// used to be inline before only the final return, so an AskUser-resolved
/// conflict whose winner happened to dedup-merge into an existing row would
/// silently keep all the losers. Hoisting it into a shared helper closes
/// that gap.
/// Retire the losers of a merge. Semantic-table losers are EXPIRED, not
/// deleted (2026-08-17, Hanli's call): stamped `expired_at` +
/// `superseded_by = successor`, they leave every default read but stay on
/// disk — a merge or digest is reversible via the unpack query
/// (`superseded_by` filter). Episodic losers stay hard-deleted: staging
/// is disposable by design, and an immortal staged row would outlive the
/// sweep that exists to kill it.
async fn apply_replace_ids(
    state: &Memory,
    replace_ids: &[String],
    successor: &str,
    mut body: serde_json::Value,
) -> serde_json::Value {
    if replace_ids.is_empty() {
        return body;
    }
    let mut replaced = Vec::new();
    let mut replaced_failed = Vec::new();
    for id in replace_ids {
        // The row this write landed in is never its own loser.
        if id == successor {
            continue;
        }
        let retired = state.store.expire(id, successor).await.unwrap_or(false)
            || state.episodic.delete(id).await.unwrap_or(false);
        if retired {
            if let Err(e) = crate::ops::notes::follow(state, id, successor).await {
                tracing::warn!("memory: the notes under {id} did not follow it: {}", e.message);
            }
            replaced.push(id.clone());
        } else {
            replaced_failed.push(id.clone());
        }
    }
    if let Some(obj) = body.as_object_mut() {
        obj.insert("replaced".to_string(), json!(replaced));
        if !replaced_failed.is_empty() {
            obj.insert("replaced_failed".to_string(), json!(replaced_failed));
        }
    }
    body
}

/// Same merge logic as `store::merge_fact` but at the HTTP layer so we
/// can compose it with a cross-store update. Takes the longer content and
/// fills missing optional fields from the candidate. The surviving row's
/// `scope` and summary stay unless empty: a fact re-said from elsewhere
/// must not leave the directory it is about.
fn merge_with_existing(
    existing: &crate::memory::Memory,
    candidate: &crate::memory::Memory,
) -> crate::memory::Memory {
    let mut merged = existing.clone();
    super::settle::merge_status(&mut merged, candidate);
    if candidate.content.len() > existing.content.len() {
        merged.reword(candidate.content.clone());
        merged.vector = candidate.vector.clone();
        merged.links = candidate.links.clone();
    }
    if merged.scope.is_none() && merged.tier != crate::memory::Tier::Core {
        merged.scope = candidate.scope.clone();
    }
    index::merge(&mut merged, candidate);
    if candidate.occurred_at.is_some() {
        merged.occurred_at = candidate.occurred_at;
    }
    if candidate.source_session.is_some() {
        merged.source_session = candidate.source_session.clone();
    }
    if candidate.host.is_some() {
        merged.host = candidate.host.clone();
    }
    if candidate.writer_session.is_some() {
        merged.writer_host = candidate.writer_host.clone();
        merged.writer_session = candidate.writer_session.clone();
    }
    merged
}

/// Wrap an [`InsertOutcome`] as the JSON payload returned by the add
/// endpoint. Always includes `action` and `fact`; on a merge also
/// includes `similarity` and `previous_id`.
fn outcome_public(outcome: &InsertOutcome) -> Value {
    match outcome {
        InsertOutcome::Added(f) => json!({
            "action": "added",
            "fact": fact_public(f),
        }),
        InsertOutcome::Merged {
            fact,
            similarity,
            previous_id,
        } => json!({
            "action": "merged",
            "similarity": similarity,
            "previous_id": previous_id,
            "fact": fact_public(fact),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Origin;

    async fn scratch_state(dir: &std::path::Path) -> std::sync::Arc<Memory> {
        crate::handle::scratch_state(dir, std::net::SocketAddr::from(([127, 0, 0, 1], 0))).await
    }

    fn row_of(content: &str, account: Option<&str>, tier: Tier) -> Row {
        let mut m = Row::new(content, MemoryType::Fact, Origin::User);
        m.account_id = account.map(str::to_string);
        m.tier = tier;
        m
    }

    /// The 2026-10-05 loss: `memory_add` merged into the row it was told to
    /// replace, then retired that same row — nothing live was left. The row
    /// a write lands in is never one of its losers; the others still retire.
    #[tokio::test]
    async fn a_replacement_never_retires_the_row_it_wrote_into() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = scratch_state(dir.path()).await;
        let kept = Row::new("kept", MemoryType::Fact, Origin::Agent);
        let other = Row::new("other", MemoryType::Fact, Origin::Agent);
        state
            .store
            .insert(&[kept.clone(), other.clone()])
            .await
            .unwrap();

        let ids = vec![kept.id.clone(), other.id.clone()];
        let body = apply_replace_ids(&state, &ids, &kept.id, json!({})).await;
        assert_eq!(body["replaced"], json!([other.id]));
        assert!(body.get("replaced_failed").is_none(), "{body}");

        let live = state.store.get(&kept.id).await.unwrap().unwrap();
        assert!(live.expired_at.is_none(), "the survivor stays live");
        let gone = state.store.get(&other.id).await.unwrap().unwrap();
        assert!(gone.expired_at.is_some());
        assert_eq!(gone.superseded_by.as_deref(), Some(kept.id.as_str()));
    }

    /// A person naming their own row gets past the check (and on to the
    /// embedder, which this test state does not have).
    #[tokio::test]
    async fn a_person_may_replace_their_own_row() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = scratch_state(dir.path()).await;
        let alex = Row::new("Alex prefers tea", MemoryType::Fact, Origin::Agent);
        let alex = Row {
            account_id: Some("u-alex".into()),
            ..alex
        };
        state.store.insert(&[alex.clone()]).await.unwrap();
        let alexs = AccountScope::Id("u-alex".into());
        let losers = locate_rows(&state, &[alex.id.clone()], &alexs)
            .await
            .unwrap();
        assert_eq!(losers.len(), 1);
        // The home account's write: a missing id is skipped; another
        // account's row is not its to replace.
        let home = AccountScope::Home(Some("u-home".into()));
        let losers = locate_rows(&state, &["nope".into()], &home).await.unwrap();
        assert!(losers.is_empty());
        assert!(locate_rows(&state, &[alex.id.clone()], &home)
            .await
            .is_err());
        assert!(locate_rows(&state, &["nope".into()], &alexs).await.is_err());
    }

    /// Exact duplicates of another person's row, in the same table and
    /// across tables, become rows of their own; the other row is not
    /// merged into, promoted over or deleted.
    #[tokio::test]
    async fn a_duplicate_of_another_persons_row_is_a_row_of_its_own() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = scratch_state(dir.path()).await;
        let same_tier = row_of("same words", Some("u-alex"), Tier::Semantic);
        let staged = row_of("staged words", Some("u-alex"), Tier::Episodic);
        state.store.insert(&[same_tier.clone()]).await.unwrap();
        state.episodic.insert(&[staged.clone()]).await.unwrap();

        let cases = [
            ("same words", Tier::Semantic),
            ("same words", Tier::Episodic),
            ("staged words", Tier::Episodic),
            ("staged words", Tier::Semantic),
        ];
        // A writer per case: each one's first copy is a row of its own.
        for (i, (content, tier)) in cases.into_iter().enumerate() {
            let writer = format!("u-other-{i}");
            let mine = row_of(content, Some(&writer), tier);
            let whose = AccountScope::Id(writer.clone());
            let data = write_row(&state, mine.clone(), &[], false, &whose)
                .await
                .unwrap();
            assert_eq!(data["action"], "added", "{content} {tier:?}: {data}");
            assert_eq!(data["fact"]["id"], mine.id.as_str());
        }

        let a = state.store.get(&same_tier.id).await.unwrap().unwrap();
        assert_eq!(
            (a.content.as_str(), a.account_id.as_deref()),
            ("same words", Some("u-alex"))
        );
        assert!(a.expired_at.is_none());
        let b = state.episodic.get(&staged.id).await.unwrap().unwrap();
        assert_eq!(b.account_id.as_deref(), Some("u-alex"));
        assert_eq!(state.store.count().await.unwrap(), 3);
        assert_eq!(state.episodic.count().await.unwrap(), 3);
    }

    /// The owner's write deduplicates and replaces as it always has.
    #[tokio::test]
    async fn the_owners_write_still_merges_and_replaces() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = scratch_state(dir.path()).await;
        let mut kept = row_of("owner words", None, Tier::Semantic);
        kept.origin = Origin::Agent;
        let mut staged = row_of("staged words", None, Tier::Episodic);
        staged.origin = Origin::Agent;
        let mut loser = row_of("old words", None, Tier::Semantic);
        loser.origin = Origin::Agent;
        state
            .store
            .insert(&[kept.clone(), loser.clone()])
            .await
            .unwrap();
        state.episodic.insert(&[staged.clone()]).await.unwrap();

        let again = row_of("owner words", None, Tier::Semantic);
        let data = write_row(
            &state,
            again,
            &[loser.id.clone()],
            false,
            &AccountScope::Home(None),
        )
        .await
        .unwrap();
        assert_eq!(data["action"], "merged", "{data}");
        assert_eq!(data["previous_id"], kept.id.as_str());
        assert_eq!(data["replaced"], json!([loser.id]));

        // Cross tier: a long-term copy promotes over the staged one.
        let promoted = row_of("staged words", None, Tier::Semantic);
        let data = write_row(&state, promoted, &[], false, &AccountScope::Home(None))
            .await
            .unwrap();
        assert_eq!(data["action"], "added", "{data}");
        assert!(state.episodic.get(&staged.id).await.unwrap().is_none());
    }

    /// A promotion writes the long-term copy before it deletes the staged
    /// one: when that write fails, the staged row is still there.
    #[tokio::test]
    async fn a_failed_promotion_keeps_the_staged_copy() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = scratch_state(dir.path()).await;
        let mut staged = row_of("staged words", None, Tier::Episodic);
        staged.origin = Origin::Agent;
        state.episodic.insert(&[staged.clone()]).await.unwrap();

        let mut promoted = row_of("staged words", None, Tier::Semantic);
        promoted.origin = Origin::Agent;
        // Not the table's vector width: the long-term write fails.
        promoted.vector = Some(vec![0.5; 3]);
        assert!(
            write_row(&state, promoted, &[], false, &AccountScope::Home(None))
                .await
                .is_err()
        );
        assert!(state.episodic.get(&staged.id).await.unwrap().is_some());
    }

    /// A batch row carries the person it was written for — a person's
    /// import is never filed as the owner's — and a batch never merges.
    #[test]
    fn a_batch_row_is_the_persons_it_was_written_for() {
        let req: AddBatchRequest = serde_json::from_value(json!({"facts": [
            {"content": "Alex prefers tea", "account_id": "u-other", "account_name": "Sam"},
            {"content": "  "},
            {"content": "owner row", "tier": "core"},
        ]}))
        .unwrap();
        let rows: Vec<Row> = req
            .facts
            .into_iter()
            .filter_map(|r| batch_row(r).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].account_id.as_deref(), Some("u-other"));
        assert_eq!(rows[0].account_name.as_deref(), Some("Sam"));
        assert_eq!(rows[1].account_id, None);
    }

    async fn call_add(state: &Arc<Memory>, verb: &str, args: Value) -> Result<Value, MemError> {
        state
            .call(&crate::Who::Owner, verb, args)
            .await?
            .into_result()
    }

    /// The tier-lock: built / fixed / tried never land in semantic through
    /// `add` or `add_batch` (MCP, REST and CLI all call these verbs).
    #[tokio::test]
    async fn built_fixed_tried_never_land_in_semantic() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        for ty in ["built", "fixed", "tried"] {
            let r = call_add(&state, "add", json!({"content": format!("{ty} one"), "type": ty, "tier": "semantic", "from": "agent"}))
                .await
                .unwrap();
            assert!(r["placed"].is_string(), "{ty}: {r}");
            assert_eq!(r["fact"]["tier"], "episodic", "{ty}");
        }
        let r = call_add(
            &state,
            "add_batch",
            json!({"facts": [
                {"content": "batch built", "type": "built", "tier": "semantic"},
                {"content": "batch core fixed", "type": "fixed", "tier": "core"},
            ]}),
        )
        .await
        .unwrap();
        assert_eq!(r["count"], 2);
        assert!(r["facts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|f| f["tier"] == "episodic"));
        assert_eq!(state.store.count().await.unwrap(), 0);
        // A replacement of a semantic status row also stays episodic.
        let old = call_add(
            &state,
            "add",
            json!({"content": "old status", "tier": "semantic", "dream": true}),
        )
        .await
        .unwrap();
        let id = old["fact"]["id"].as_str().unwrap().to_string();
        let r = call_add(
            &state,
            "add",
            json!({"content": "new status", "type": "built", "replace_ids": [id]}),
        )
        .await
        .unwrap();
        assert_eq!(r["fact"]["tier"], "episodic");
        // The person's own "remember this" keeps its tier, built or not.
        let r = call_add(&state, "add", json!({"content": "I shipped it", "type": "built", "tier": "semantic", "from": "user", "user_directed": true})).await.unwrap();
        assert_eq!(r["fact"]["tier"], "semantic");
        // Without it, even their words stage.
        let r = call_add(&state, "add", json!({"content": "I shipped it too", "type": "built", "tier": "semantic", "from": "user"})).await.unwrap();
        assert_eq!(r["fact"]["tier"], "episodic");
    }

    /// A status a replacement inherits reopens no ordinary row of the
    /// person's whose words it happens to have.
    #[tokio::test]
    async fn an_inherited_status_is_no_way_around_the_voice_guard() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let id = |v: &Value| v["fact"]["id"].as_str().unwrap().to_string();
        let his = id(&call_add(&state, "add", json!({"content": "他定了周三", "from": "user"})).await.unwrap());
        let open = id(&call_add(&state, "add", json!({"content": "还没定\n[2026-12-01] 待定", "status": "todo"})).await.unwrap());
        let call = json!({"content": "他定了周三", "replace_ids": [open]});
        assert!(call_add(&state, "add", call).await.is_err());
        assert!(state.episodic.get(&his).await.unwrap().unwrap().status.is_none());
        assert!(state.episodic.get(&open).await.unwrap().is_some());
    }

    /// An import carries each row's status.
    #[tokio::test]
    async fn a_batch_keeps_each_rows_status() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let mut facts = Vec::new();
        for status in ["", "todo", "active", "close"] {
            let mut row = Row::new(format!("row {status}"), MemoryType::Fact, Default::default());
            row.status = status.parse().unwrap_or_default();
            row.tier = Tier::Episodic;
            facts.push(serde_json::to_value(&row).unwrap());
        }
        let out = call_add(&state, "add_batch", json!({"facts": facts})).await.unwrap();
        let got: Vec<&str> = out["facts"].as_array().unwrap().iter().map(|f| f["status"].as_str().unwrap_or("")).collect();
        assert_eq!(got, ["", "todo", "active", "close"]);
    }

    #[tokio::test]
    async fn unsettled_replacements_and_duplicate_promotions_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new()).await.unwrap();
        let a = call_add(&state, "add", json!({"content":"未完成\n[2026-12-01] 待定", "status":"todo"})).await.unwrap();
        let id = a["fact"]["id"].as_str().unwrap();
        for args in [json!({"content":"后续", "replace_ids":[id], "tier":"semantic", "dream":true}), json!({"content":"未完成\n[2026-12-01] 待定", "tier":"semantic", "dream":true})] {
            assert!(call_add(&state, "add", args).await.is_err());
            assert!(state.episodic.get(id).await.unwrap().is_some());
        }
    }

    #[tokio::test]
    async fn status_roundtrips_and_merges() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        for status in ["none", "todo", "active", "close"] {
            let added = call_add(&state, "add", json!({"content": format!("status {status}\n[2026-12-01] why"), "status": status, "skip_dedup": true})).await.unwrap();
            let id = added["fact"]["id"].as_str().unwrap();
            let got = call_add(&state, "get", json!({"id": id})).await.unwrap();
            assert_eq!(
                got.get("status").and_then(Value::as_str),
                if status == "none" { None } else { Some(status) }
            );
            let listed = call_add(&state, "list", json!({"status": status}))
                .await
                .unwrap();
            assert!(listed.to_string().contains(id), "{listed}");
            let moved = call_add(
                &state,
                "update",
                json!({"id": id, "tier": "semantic", "user_directed": true}),
            )
            .await
            .unwrap();
            assert_eq!(
                moved.get("status").and_then(Value::as_str),
                if status == "none" { None } else { Some(status) }
            );
            let changed = call_add(&state, "update", json!({"id": id, "status": "close"}))
                .await
                .unwrap();
            assert_eq!(changed["status"], "close");
        }
        let a = call_add(
            &state,
            "add",
            json!({"content": "unfinished merge\n[2026-12-01] why", "status": "todo"}),
        )
        .await
        .unwrap();
        let id = a["fact"]["id"].as_str().unwrap();
        let b = call_add(
            &state,
            "add",
            json!({"content": "merged unfinished", "replace_ids": [id]}),
        )
        .await
        .unwrap();
        assert_eq!(b["fact"]["status"], "todo");
        for bad in ["unknown", "solve", "solved", "new"] {
            assert!(call_add(&state, "add", json!({"content": "bad status", "status": bad})).await.is_err(), "{bad}");
        }
        // A todo says why it is open, in a dated line of the same write.
        assert!(call_add(&state, "add", json!({"content": "no reason", "status": "todo"})).await.is_err());
    }

    #[tokio::test]
    async fn dream_core_preference_is_placed_in_semantic() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let r = call_add(
            &state,
            "add",
            json!({"content": "prefers tea", "type": "preference", "tier": "core", "dream": true}),
        )
        .await
        .unwrap();
        assert_eq!(r["fact"]["tier"], "semantic");
        assert_eq!(
            r["placed"],
            "semantic: core holds only facts of who the person is"
        );
        let r = call_add(
            &state,
            "add",
            json!({"content": "lives here", "type": "fact", "tier": "core", "dream": true}),
        )
        .await
        .unwrap();
        assert_eq!(r["fact"]["tier"], "core");
        let r = call_add(&state, "add", json!({"content": "remember my preference", "type": "preference", "tier": "core", "user_directed": true})).await.unwrap();
        assert_eq!(r["fact"]["tier"], "core");
        let r = call_add(
            &state,
            "add",
            json!({"content": "unwarranted preference", "type": "preference", "tier": "core"}),
        )
        .await
        .unwrap();
        assert_eq!(r["fact"]["tier"], "episodic");
    }

    /// Semantic and core refuse content over 600 characters (not the user's)
    /// once the write has a warrant to reach them; without one it stages.
    #[tokio::test]
    async fn semantic_and_core_are_capped_at_600_chars() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        let long = "x".repeat(601);
        for tier in ["semantic", "core"] {
            let e = call_add(
                &state,
                "add",
                json!({"content": long, "tier": tier, "user_directed": true}),
            )
            .await
            .unwrap_err();
            assert!(
                e.message
                    .contains("too long for semantic: 601 characters, the limit is 600."),
                "{e:?}"
            );
            assert!(!e.message.contains('\n'), "one line: {e:?}");
        }
        let e = call_add(
            &state,
            "add_batch",
            json!({"facts": [{"content": long, "tier": "semantic", "dream": true}]}),
        )
        .await;
        assert!(e.is_err());
        let ok = call_add(
            &state,
            "add",
            json!({"content": "x".repeat(600), "tier": "semantic", "dream": true}),
        )
        .await
        .unwrap();
        assert_eq!(ok["fact"]["tier"], "semantic");
        assert!(
            call_add(&state, "add", json!({"content": long, "tier": "episodic"}))
                .await
                .is_ok()
        );
        assert!(call_add(
            &state,
            "add",
            json!({"content": long, "tier": "semantic", "from": "user", "user_directed": true})
        )
        .await
        .is_ok());
        // No warrant: staged, so nothing to cap.
        let staged = call_add(
            &state,
            "add",
            json!({"content": "y".repeat(601), "tier": "semantic"}),
        )
        .await
        .unwrap();
        assert_eq!(staged["fact"]["tier"], "episodic");
    }

    /// A log row (built/fixed/tried) never reaches semantic by any path:
    /// plain add, a replacement, a staged copy's "promotion", a batch.
    /// A from=user fixed row still may.
    #[tokio::test]
    async fn a_log_row_never_reaches_semantic() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::hosted::open_quiet_fake(dir.path(), String::new())
            .await
            .unwrap();
        for ty in ["built", "fixed", "tried"] {
            for from in ["derived", "agent"] {
                let c = format!("{ty} {from} words");
                let r = call_add(
                    &state,
                    "add",
                    json!({"content": c, "type": ty, "from": from, "tier": "semantic"}),
                )
                .await
                .unwrap();
                assert_eq!(r["fact"]["tier"], "episodic", "{r}");
                // The old promotion shape: same words already staged.
                let r = call_add(
                    &state,
                    "add",
                    json!({"content": c, "type": ty, "from": from, "tier": "semantic"}),
                )
                .await
                .unwrap();
                assert_eq!(r["fact"]["tier"], "episodic", "{r}");
                let id = r["fact"]["id"].as_str().unwrap().to_string();
                let r = call_add(&state, "add", json!({"content": format!("{c} v2"), "type": ty, "from": from, "tier": "semantic", "replace_ids": [id]})).await.unwrap();
                assert_eq!(r["fact"]["tier"], "episodic", "{r}");
            }
        }
        let b = call_add(&state, "add_batch", json!({"facts": [{"content": "batch fixed", "type": "fixed", "tier": "semantic", "dream": true}]})).await.unwrap();
        assert!(!b.to_string().contains("\"semantic\""), "{b}");
        let r = call_add(&state, "add", json!({"content": "user fixed", "type": "fixed", "from": "user", "tier": "semantic", "user_directed": true})).await.unwrap();
        assert_eq!(r["fact"]["tier"], "semantic", "{r}");
    }
}
